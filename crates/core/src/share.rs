//! Analyse partagée avec un assistant IA : un fichier local, écrit seulement à la demande de l'utilisateur.
//!
//! Il contient des noms, des tailles et des dates, jamais de contenu. Les noms de fichiers sensibles
//! (identité, argent, mots de passe…) sont remplacés avant l'écriture : ils ne figurent pas dans le fichier.
use crate::advice;
use crate::lang::tr;
use crate::names::ExtTable;
use crate::tree::*;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 16] = b"DirScope share 1";
/// Nom affiché à la place d'un nom sensible.
pub const PRIVATE: &str = "[private name]";
const NODE: usize = 48;

pub struct Shared {
    pub tree: Tree,
    /// Secondes Unix.
    pub at: u64,
    /// Capacité et espace libre, si connus.
    pub space: Option<(u64, u64)>,
}

pub fn file() -> Option<PathBuf> {
    Some(crate::sys::data_dir()?.join("shared-analysis.bin"))
}

pub fn save(tree: &Tree, space: Option<(u64, u64)>, path: &Path) -> io::Result<()> {
    let hidden = advice::private_names(tree);
    // Zone de noms reconstruite : ni noms sensibles, ni noms d'éléments supprimés.
    let mut names = PRIVATE.as_bytes().to_vec();
    let mut nodes = Vec::with_capacity(tree.nodes.len() * NODE);
    for (i, n) in tree.nodes.iter().enumerate() {
        let mut n = *n;
        n.flags &= !F_EXPANDED;
        if n.has(F_DELETED) {
            (n.name_off, n.name_len) = (0, 0);
        } else if hidden[i] {
            n.flags |= F_PRIVATE;
            (n.name_off, n.name_len) = (0, PRIVATE.len() as u16);
        } else {
            let at = names.len();
            names.extend_from_slice(tree.name(i as u32));
            n.name_off = u32::try_from(at).map_err(|_| io::Error::other(tr("analyse trop grande pour être partagée", "analysis too large to share")))?;
        }
        for v in [n.alloc, n.logical] {
            nodes.extend_from_slice(&v.to_le_bytes());
        }
        for v in [n.parent, n.first_child, n.child_count, n.files, n.mtime, n.name_off] {
            nodes.extend_from_slice(&v.to_le_bytes());
        }
        for v in [n.name_len, n.ext, n.flags, n.used_day] {
            nodes.extend_from_slice(&v.to_le_bytes());
        }
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (total, free) = space.unwrap_or((0, 0));
    let mut head = vec![];
    for v in [now, total, free, tree.nodes.len() as u64, names.len() as u64, tree.exts.list.len() as u64] {
        head.extend_from_slice(&v.to_le_bytes());
    }
    for e in &tree.exts.list {
        head.push(e.len() as u8);
        head.extend_from_slice(e);
    }
    let mut sum = blake3::Hasher::new();
    for part in [&head, &nodes, &names] {
        sum.update(part);
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    // Écrit à côté puis renommé : un lecteur ne voit jamais un fichier incomplet.
    let tmp = path.with_extension("tmp");
    let done = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        for part in [&MAGIC[..], sum.finalize().as_bytes(), &head, &nodes, &names] {
            f.write_all(part)?;
        }
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Relit une analyse. Un fichier abîmé ou d'une autre version est refusé, jamais interprété.
pub fn load(path: &Path) -> io::Result<Shared> {
    let data = std::fs::read(path)?;
    parse(&data).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidData, tr("analyse partagée illisible : partagez-la à nouveau", "unreadable shared analysis: share it again"))
    })
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, b) = self.0.split_at_checked(n)?;
        self.0 = b;
        Some(a)
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
}

fn parse(data: &[u8]) -> Option<Shared> {
    let mut r = Reader(data);
    if r.take(16)? != MAGIC || r.take(32)? != blake3::hash(data.get(48..)?).as_bytes() {
        return None;
    }
    let (at, total, free) = (r.u64()?, r.u64()?, r.u64()?);
    let (count, bytes, exts) = (r.u64()? as usize, r.u64()? as usize, r.u64()? as usize);
    let mut table = ExtTable::default();
    for k in 0..exts {
        let n = r.take(1)?[0] as usize;
        if table.intern(r.take(n)?) as usize != k {
            return None;
        }
    }
    let mut n = Reader(r.take(count.checked_mul(NODE)?)?);
    let names = r.take(bytes)?.to_vec();
    let mut nodes = Vec::with_capacity(count);
    for _ in 0..count {
        let node = Node {
            alloc: n.u64()?,
            logical: n.u64()?,
            parent: n.u32()?,
            first_child: n.u32()?,
            child_count: n.u32()?,
            files: n.u32()?,
            mtime: n.u32()?,
            name_off: n.u32()?,
            name_len: n.u16()?,
            ext: n.u16()?,
            flags: n.u16()?,
            used_day: n.u16()?,
        };
        let fits = node.name_off as usize + node.name_len as usize <= bytes
            && (node.ext as usize) < table.list.len()
            && (node.child_count == 0 || node.first_child as usize + node.child_count as usize <= count)
            && (node.parent == NONE || (node.parent as usize) < count);
        if !fits {
            return None;
        }
        nodes.push(node);
    }
    (nodes.first()?.parent == NONE && r.0.is_empty()).then(|| Shared { tree: Tree { nodes, names, exts: table }, at, space: (total > 0).then_some((total, free)) })
}
