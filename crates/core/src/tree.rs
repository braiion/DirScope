//! Arbre compact : un seul tableau de nœuds de 48 octets et une seule zone de noms.
//!
//! Invariants :
//! * les enfants d'un dossier sont contigus et triés par taille allouée décroissante ;
//! * tout parent a un indice inférieur à celui de ses enfants au sortir de l'assemblage.
use crate::names::ExtTable;
use rayon::prelude::*;

pub const NONE: u32 = u32::MAX;

pub const F_DIR: u16 = 1;
/// Autre nom d'un fichier déjà compté : taille allouée ramenée à 0.
pub const F_HARDLINK: u16 = 1 << 1;
/// Lien symbolique ou jonction, jamais suivi.
pub const F_LINK: u16 = 1 << 2;
/// Contenu dans le cloud : le lire déclencherait un téléchargement.
pub const F_CLOUD: u16 = 1 << 3;
/// Dossier illisible (droits insuffisants...).
pub const F_ERROR: u16 = 1 << 4;
/// Métadonnées NTFS ($MFT, $LogFile...) : non supprimables.
pub const F_META: u16 = 1 << 5;
/// État d'affichage, porté par le nœud pour survivre aux déplacements.
pub const F_EXPANDED: u16 = 1 << 6;
pub const F_DELETED: u16 = 1 << 7;
/// Attribut « système » de Windows (pour un dossier : système et caché).
pub const F_SYSTEM: u16 = 1 << 8;
/// Nom sensible, masqué dans une analyse partagée.
pub const F_PRIVATE: u16 = 1 << 9;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct Node {
    pub alloc: u64,
    pub logical: u64,
    pub parent: u32,
    pub first_child: u32,
    pub child_count: u32,
    /// Nombre de fichiers du sous-arbre (1 pour un fichier).
    pub files: u32,
    /// Secondes Unix ; maximum du sous-arbre pour un dossier.
    pub mtime: u32,
    pub name_off: u32,
    pub name_len: u16,
    pub ext: u16,
    pub flags: u16,
    /// Dernier signe d'activité (ouverture, modification ou création), en jours depuis 1970.
    /// Pour un dossier : le plus récent de ses fichiers, 0 s'il n'en contient pas.
    pub used_day: u16,
}
const _: () = assert!(std::mem::size_of::<Node>() == 48);

impl Node {
    pub fn is_dir(&self) -> bool {
        self.flags & F_DIR != 0
    }
    pub fn has(&self, f: u16) -> bool {
        self.flags & f != 0
    }
}

pub struct Tree {
    pub nodes: Vec<Node>,
    pub names: Vec<u8>,
    pub exts: ExtTable,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct ExtStat {
    pub ext: u16,
    pub alloc: u64,
    pub logical: u64,
    pub files: u64,
}

/// Déplacement d'un nœud parmi ses frères : `from` va en `to`, les suivants reculent d'une case.
#[derive(Clone, Copy, Debug)]
pub struct Move {
    pub from: u32,
    pub to: u32,
}

impl Move {
    pub fn apply(&self, i: u32) -> u32 {
        if i == self.from {
            self.to
        } else if i > self.from && i <= self.to {
            i - 1
        } else {
            i
        }
    }
}

impl Tree {
    pub fn name(&self, i: u32) -> &[u8] {
        let n = &self.nodes[i as usize];
        &self.names[n.name_off as usize..n.name_off as usize + n.name_len as usize]
    }

    pub fn display_name(&self, i: u32) -> std::borrow::Cow<'_, str> {
        if i == 0 && self.is_combined() {
            return crate::lang::tr("Tous les emplacements", "All locations").into();
        }
        String::from_utf8_lossy(self.name(i))
    }

    pub fn ext_name(&self, ext: u16) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.exts.list[ext as usize])
    }

    pub fn children(&self, i: u32) -> std::ops::Range<u32> {
        let n = &self.nodes[i as usize];
        n.first_child..n.first_child + n.child_count
    }

    pub fn is_ancestor(&self, anc: u32, mut i: u32) -> bool {
        while i != NONE {
            if i == anc {
                return true;
            }
            i = self.nodes[i as usize].parent;
        }
        false
    }

    /// Chemin complet, en octets WTF-8 (Windows) ou bruts (Unix).
    pub fn path_bytes(&self, mut i: u32) -> Vec<u8> {
        let mut chain = vec![];
        while i != NONE {
            chain.push(i);
            i = self.nodes[i as usize].parent;
        }
        let sep = std::path::MAIN_SEPARATOR as u8;
        let mut out = Vec::new();
        for &c in chain.iter().rev() {
            if !out.is_empty() && out.last() != Some(&sep) {
                out.push(sep);
            }
            out.extend_from_slice(self.name(c));
        }
        out
    }

    pub fn path(&self, i: u32) -> std::path::PathBuf {
        let b = self.path_bytes(i);
        #[cfg(unix)]
        return <std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(b).into();
        #[cfg(windows)]
        return <std::ffi::OsString as std::os::windows::ffi::OsStringExt>::from_wide(&crate::names::wtf8_to_wide(&b)).into();
    }

    /// Élément désigné par son chemin complet ; sans tenir compte de la casse sous Windows.
    pub fn find_path(&self, path: &str) -> Option<u32> {
        let norm = |s: &str| if cfg!(windows) { s.replace('/', "\\").to_lowercase() } else { s.to_owned() };
        let sep = std::path::MAIN_SEPARATOR;
        let want = norm(path.trim());
        self.roots().find_map(|r| {
            let root = norm(&self.display_name(r));
            let rest = want.strip_prefix(root.trim_end_matches(sep))?;
            if !rest.is_empty() && !rest.starts_with(sep) {
                return None;
            }
            rest.split(sep).filter(|c| !c.is_empty()).try_fold(r, |dir, c| self.children(dir).find(|&k| norm(&self.display_name(k)) == c))
        })
    }

    pub fn display_path(&self, i: u32) -> String {
        if i == 0 && self.is_combined() {
            return self.display_name(0).into_owned();
        }
        String::from_utf8_lossy(&self.path_bytes(i)).into_owned()
    }

    /// Réunit plusieurs arbres sous une racine sans nom, sans chemin sur le disque.
    pub fn combine(mut trees: Vec<Tree>) -> std::io::Result<Tree> {
        if trees.len() == 1 {
            return Ok(trees.remove(0));
        }
        let count: usize = 1 + trees.iter().map(|t| t.nodes.len()).sum::<usize>();
        let bytes: usize = trees.iter().map(|t| t.names.len()).sum();
        if count >= NONE as usize || bytes > u32::MAX as usize {
            return Err(std::io::Error::other(crate::lang::tr("trop d'éléments pour un seul affichage : analysez moins de disques à la fois", "too many items for a single view: scan fewer drives at once")));
        }
        trees.sort_by_key(|t| std::cmp::Reverse(t.nodes[0].alloc));
        let roots = trees.len() as u32;
        let mut out = Tree { nodes: Vec::with_capacity(count), names: Vec::with_capacity(bytes), exts: ExtTable::default() };
        let mut top = Node { parent: NONE, first_child: 1, child_count: roots, flags: F_DIR | F_EXPANDED | F_META, ..Node::default() };
        for t in &trees {
            let r = &t.nodes[0];
            top.alloc += r.alloc;
            top.logical += r.logical;
            top.files += r.files;
            top.mtime = top.mtime.max(r.mtime);
            top.used_day = top.used_day.max(r.used_day);
        }
        // Racines côte à côte, puis le reste de chaque arbre : les fratries restent contiguës.
        out.nodes.push(top);
        out.nodes.extend(trees.iter().map(|t| t.nodes[0]));
        for (k, t) in trees.into_iter().enumerate() {
            let rank = 1 + k as u32;
            let shift = out.nodes.len() as u32 - 1;
            let base = out.names.len() as u32;
            let at = |i: u32| if i == 0 { rank } else { i + shift };
            let remap: Vec<u16> = t.exts.list.iter().map(|e| out.exts.intern(e)).collect();
            let fix = |n: &Node| Node {
                parent: if n.parent == NONE { 0 } else { at(n.parent) },
                first_child: n.first_child + shift,
                name_off: n.name_off + base,
                ext: remap[n.ext as usize],
                ..*n
            };
            out.nodes[rank as usize] = Node { flags: t.nodes[0].flags & !F_EXPANDED, ..fix(&t.nodes[0]) };
            out.nodes.par_extend(t.nodes[1..].par_iter().map(fix));
            out.names.extend_from_slice(&t.names);
        }
        Ok(out)
    }

    /// Plusieurs emplacements réunis : le nœud 0 n'existe pas sur le disque.
    pub fn is_combined(&self) -> bool {
        self.nodes[0].name_len == 0
    }

    /// Racines réelles : disques ou dossiers analysés.
    pub fn roots(&self) -> std::ops::Range<u32> {
        if self.is_combined() {
            self.children(0)
        } else {
            0..1
        }
    }

    /// Nombre de dossiers, hors racines.
    pub fn dir_count(&self) -> u64 {
        let dirs = self.nodes.iter().filter(|n| n.is_dir() && !n.has(F_DELETED)).count();
        (dirs - self.roots().len() - self.is_combined() as usize) as u64
    }

    /// Statistiques par extension, triées par taille décroissante.
    pub fn ext_stats(&self) -> Vec<ExtStat> {
        let n = self.exts.list.len();
        let mut stats = self
            .nodes
            .par_chunks(1 << 16)
            .fold(
                || vec![ExtStat::default(); n],
                |mut acc, chunk| {
                    for f in chunk.iter().filter(|f| !f.has(F_DIR | F_DELETED)) {
                        let s = &mut acc[f.ext as usize];
                        s.alloc += f.alloc;
                        s.logical += f.logical;
                        s.files += 1;
                    }
                    acc
                },
            )
            .reduce(
                || vec![ExtStat::default(); n],
                |mut a, b| {
                    for (x, y) in a.iter_mut().zip(b) {
                        x.alloc += y.alloc;
                        x.logical += y.logical;
                        x.files += y.files;
                    }
                    a
                },
            );
        stats.iter_mut().enumerate().for_each(|(i, s)| s.ext = i as u16);
        stats.retain(|s| s.files > 0);
        stats.sort_unstable_by_key(|s| std::cmp::Reverse((s.alloc, s.logical, s.files)));
        stats
    }

    /// Les `n` plus gros fichiers, sans trier tout l'arbre.
    pub fn top_files(&self, n: usize) -> Vec<u32> {
        let key = |&i: &u32| {
            let f = &self.nodes[i as usize];
            (std::cmp::Reverse((f.alloc, f.logical)), i)
        };
        let cut = |mut v: Vec<u32>| {
            if v.len() > n {
                if n > 0 {
                    v.select_nth_unstable_by_key(n - 1, key);
                }
                v.truncate(n);
            }
            v
        };
        let mut v = (0..self.nodes.len() as u32)
            .into_par_iter()
            .with_min_len(1 << 14)
            .fold(Vec::new, |mut v, i| {
                if !self.nodes[i as usize].has(F_DIR | F_DELETED) {
                    v.push(i);
                    if v.len() >= 2 * n + 4096 {
                        v = cut(v);
                    }
                }
                v
            })
            .reduce(Vec::new, |mut a, b| {
                a.extend(b);
                cut(a)
            });
        v = cut(v);
        v.sort_unstable_by_key(key);
        v
    }

    /// Recherche par sous-chaîne, insensible à la casse ; les plus gros d'abord.
    pub fn search(&self, query: &str, limit: usize) -> Vec<u32> {
        let q = query.to_lowercase();
        if q.is_empty() {
            return vec![];
        }
        let ascii = q.is_ascii();
        let qb = q.as_bytes();
        let hit = |name: &[u8]| {
            if ascii {
                name.windows(qb.len()).any(|w| w.eq_ignore_ascii_case(qb))
            } else {
                String::from_utf8_lossy(name).to_lowercase().contains(&q)
            }
        };
        let mut v: Vec<u32> = (1..self.nodes.len() as u32)
            .into_par_iter()
            .with_min_len(1 << 12)
            .filter(|&i| !self.nodes[i as usize].has(F_DELETED) && hit(self.name(i)))
            .collect();
        v.par_sort_unstable_by_key(|&i| (std::cmp::Reverse(self.nodes[i as usize].alloc), i));
        v.truncate(limit);
        v
    }

    /// Retire un élément supprimé du disque : totaux et tri des ancêtres sont corrigés sur place,
    /// en temps proportionnel au nombre de frères, sans nouveau balayage.
    /// Les indices ayant bougé, appliquer les [`Move`] renvoyés, dans l'ordre, à tout indice conservé.
    pub fn remove(&mut self, i: u32) -> Vec<Move> {
        let gone = self.nodes[i as usize];
        let mut stack = vec![i];
        while let Some(x) = stack.pop() {
            stack.extend(self.children(x));
            self.nodes[x as usize].flags |= F_DELETED;
        }
        {
            let n = &mut self.nodes[i as usize];
            (n.alloc, n.logical, n.files, n.child_count) = (0, 0, 0, 0);
        }
        let mut p = gone.parent;
        while p != NONE {
            let n = &mut self.nodes[p as usize];
            n.alloc -= gone.alloc;
            n.logical -= gone.logical;
            n.files -= gone.files;
            p = n.parent;
        }
        let mut moves = vec![];
        let mut cur = i;
        loop {
            let parent = self.nodes[cur as usize].parent;
            if parent == NONE {
                return moves;
            }
            let end = self.children(parent).end;
            let alloc = self.nodes[cur as usize].alloc;
            let dead = self.nodes[cur as usize].has(F_DELETED);
            let mut to = cur;
            while to + 1 < end && (dead || self.nodes[to as usize + 1].alloc > alloc) {
                to += 1;
            }
            if to != cur {
                self.nodes[cur as usize..=to as usize].rotate_left(1);
                for k in cur..=to {
                    for c in self.children(k) {
                        self.nodes[c as usize].parent = k;
                    }
                }
                moves.push(Move { from: cur, to });
            }
            if dead {
                // L'élément supprimé est désormais le dernier : il sort de la plage du parent.
                self.nodes[parent as usize].child_count -= 1;
            }
            cur = parent;
        }
    }
}
