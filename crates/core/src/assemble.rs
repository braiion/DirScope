//! Construction de l'arbre final à partir des listes produites par les threads de balayage.
//!
//! Aucun compteur partagé pendant le balayage : tout est agrégé ici, en passes linéaires.
use crate::names::ExtTable;
use crate::tree::*;
use rayon::prelude::*;
use std::io;

/// Élément brut. `key` identifie un dossier (NONE pour un fichier), `parent` est la clé du dossier parent.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub alloc: u64,
    pub logical: u64,
    pub parent: u32,
    pub key: u32,
    pub mtime: u32,
    pub name_off: u32,
    pub name_len: u16,
    pub ext: u16,
    pub flags: u16,
    pub used_day: u16,
}

/// Résultat local d'un thread.
#[derive(Default)]
pub struct Part {
    pub entries: Vec<Entry>,
    pub names: Vec<u8>,
    pub exts: ExtTable,
}

pub struct Root {
    pub key: u32,
    pub name: Vec<u8>,
    /// Espace occupé par le dossier racine lui-même.
    pub alloc: u64,
    pub mtime: u32,
}

/// Fusionne les zones locales : noms concaténés, extensions renumérotées.
pub fn merge(parts: Vec<Part>) -> io::Result<Part> {
    let total: usize = parts.iter().map(|p| p.names.len()).sum();
    let count: usize = parts.iter().map(|p| p.entries.len()).sum();
    if total > u32::MAX as usize - (1 << 16) || count >= NONE as usize - 1 {
        return Err(io::Error::other(crate::lang::tr("volume trop grand (plus de 4 milliards d'éléments ou 4 Go de noms)", "volume too large (over 4 billion items or 4 GB of names)")));
    }
    let mut it = parts.into_iter();
    let Some(mut out) = it.next() else { return Ok(Part::default()) };
    out.entries.reserve_exact(count - out.entries.len());
    out.names.reserve_exact(total - out.names.len());
    for p in it {
        let base = out.names.len() as u32;
        let remap: Vec<u16> = p.exts.list.iter().map(|e| out.exts.intern(e)).collect();
        out.names.extend_from_slice(&p.names);
        out.entries.extend(p.entries.iter().map(|e| Entry {
            name_off: e.name_off + base,
            ext: remap[e.ext as usize],
            ..*e
        }));
    }
    Ok(out)
}

#[derive(Clone, Copy, Default)]
struct Slot {
    alloc: u64,
    entry: u32,
    key: u32,
}

#[derive(Clone, Copy, Default)]
struct Sum {
    alloc: u64,
    logical: u64,
    files: u32,
    mtime: u32,
    used: u16,
}

impl Sum {
    fn add(&mut self, o: Sum) {
        self.alloc += o.alloc;
        self.logical += o.logical;
        self.files += o.files;
        self.mtime = self.mtime.max(o.mtime);
        self.used = self.used.max(o.used);
    }
}

/// Renvoie l'arbre et le nombre d'éléments non rattachés à la racine.
pub fn assemble(part: Part, key_count: usize, root: Root) -> io::Result<(Tree, u64)> {
    let Part { entries, mut names, exts } = part;

    // 1. Regroupement par dossier : tri par dénombrement.
    let mut start = vec![0u32; key_count + 1];
    for e in &entries {
        start[e.parent as usize + 1] += 1;
    }
    for i in 0..key_count {
        start[i + 1] += start[i];
    }
    let mut cursor = start.clone();
    let mut slots = vec![Slot::default(); entries.len()];
    for (i, e) in entries.iter().enumerate() {
        let c = &mut cursor[e.parent as usize];
        slots[*c as usize] = Slot { alloc: e.alloc, entry: i as u32, key: e.key };
        *c += 1;
    }
    drop(cursor);
    let range = |k: u32| start[k as usize] as usize..start[k as usize + 1] as usize;

    // 2. Dossiers atteignables, en largeur. Un cycle ou un orphelin n'est par construction pas visité.
    let mut order: Vec<(u32, u32)> = vec![(root.key, NONE)]; // (clé, position du parent)
    let mut i = 0;
    while i < order.len() {
        for s in &slots[range(order[i].0)] {
            if s.key != NONE && s.key != root.key {
                order.push((s.key, i as u32));
            }
        }
        i += 1;
    }

    // 3. Totaux : fichiers directs en parallèle, puis une remontée linéaire.
    let mut sums: Vec<Sum> = order
        .par_iter()
        .map(|&(k, _)| {
            let mut t = Sum::default();
            for s in &slots[range(k)] {
                let e = &entries[s.entry as usize];
                t.add(Sum { alloc: e.alloc, logical: e.logical, files: (s.key == NONE) as u32, mtime: e.mtime, used: if s.key == NONE { e.used_day } else { 0 } });
            }
            t
        })
        .collect();
    sums[0].alloc += root.alloc;
    sums[0].mtime = sums[0].mtime.max(root.mtime);
    for i in (1..order.len()).rev() {
        let s = sums[i];
        sums[order[i].1 as usize].add(s);
    }
    let mut by_key = vec![NONE; key_count];
    for (i, &(k, _)) in order.iter().enumerate() {
        by_key[k as usize] = i as u32;
    }
    drop(order);

    // `sums` contient le contenu ; l'espace propre du dossier est dans son entrée.
    let own = |e: &Entry| e.alloc;

    // 4. Tri de chaque fratrie par taille totale.
    {
        let mut slices: Vec<&mut [Slot]> = Vec::with_capacity(key_count / 4);
        let mut rest = &mut slots[..];
        for k in 0..key_count {
            let (a, b) = rest.split_at_mut((start[k + 1] - start[k]) as usize);
            rest = b;
            if !a.is_empty() && by_key[k] != NONE {
                slices.push(a);
            }
        }
        slices.into_par_iter().with_min_len(64).for_each(|sl| {
            for s in sl.iter_mut() {
                if s.key != NONE {
                    s.alloc += sums[by_key[s.key as usize] as usize].alloc;
                }
            }
            let key = |s: &Slot| (std::cmp::Reverse(s.alloc), s.entry);
            if sl.len() > 1 << 16 {
                sl.par_sort_unstable_by_key(key);
            } else {
                sl.sort_unstable_by_key(key);
            }
        });
    }

    // 5. Position finale de chaque fratrie, en largeur, puis écriture parallèle des nœuds.
    struct Block {
        key: u32,
        parent: u32,
        first: u32,
    }
    let mut blocks = vec![Block { key: root.key, parent: 0, first: 1 }];
    let mut next = 1 + range(root.key).len() as u32;
    let mut first_of = vec![0u32; key_count];
    first_of[root.key as usize] = 1;
    let mut i = 0;
    while i < blocks.len() {
        let (k, first) = (blocks[i].key, blocks[i].first);
        for (j, s) in slots[range(k)].iter().enumerate() {
            if s.key != NONE && s.key != root.key {
                first_of[s.key as usize] = next;
                let len = range(s.key).len() as u32;
                if len > 0 {
                    blocks.push(Block { key: s.key, parent: first + j as u32, first: next });
                }
                next += len;
            }
        }
        i += 1;
    }
    let unreachable = entries.len() as u64 - (next as u64 - 1);

    let mut nodes = vec![Node::default(); next as usize];
    {
        let (head, mut rest) = nodes.split_at_mut(1);
        let t = sums[0];
        head[0] = Node {
            alloc: t.alloc,
            logical: t.logical,
            files: t.files,
            mtime: t.mtime,
            used_day: t.used,
            parent: NONE,
            first_child: 1,
            child_count: range(root.key).len() as u32,
            name_off: names.len() as u32,
            name_len: root.name.len() as u16,
            flags: F_DIR | F_EXPANDED,
            ..Node::default()
        };
        let mut jobs = Vec::with_capacity(blocks.len());
        for b in &blocks {
            let (a, r) = rest.split_at_mut(range(b.key).len());
            rest = r;
            jobs.push((b, a));
        }
        jobs.into_par_iter().with_min_len(64).for_each(|(b, out)| {
            for (n, s) in out.iter_mut().zip(&slots[range(b.key)]) {
                let e = &entries[s.entry as usize];
                *n = Node {
                    alloc: e.alloc,
                    logical: e.logical,
                    files: 1,
                    mtime: e.mtime,
                    parent: b.parent,
                    name_off: e.name_off,
                    name_len: e.name_len,
                    ext: e.ext,
                    flags: e.flags,
                    used_day: if s.key == NONE { e.used_day } else { 0 },
                    ..Node::default()
                };
                if s.key != NONE && s.key != root.key {
                    let t = sums[by_key[s.key as usize] as usize];
                    n.alloc = own(e) + t.alloc;
                    n.logical = t.logical;
                    n.files = t.files;
                    n.used_day = t.used;
                    n.mtime = e.mtime.max(t.mtime);
                    n.first_child = first_of[s.key as usize];
                    n.child_count = range(s.key).len() as u32;
                }
            }
        });
    }
    names.extend_from_slice(&root.name);
    Ok((Tree { nodes, names, exts }, unreachable))
}
