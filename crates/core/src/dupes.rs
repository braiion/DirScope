//! Recherche de doublons en trois filtres : taille, puis début + fin, puis contenu entier (BLAKE3).
use crate::scan::Progress;
use crate::tree::*;
use rayon::prelude::*;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::Ordering::Relaxed;

#[derive(Clone, Debug)]
pub struct DupeGroup {
    pub size: u64,
    pub files: Vec<u32>,
}

impl DupeGroup {
    /// Espace libéré en ne gardant qu'un exemplaire.
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64 - 1)
    }
}

const EDGE: u64 = 16 * 1024;
type Hash = [u8; 32];

/// Sous-arbre `root`, fichiers d'au moins `min_size` octets.
/// Les fichiers cloud, liens et noms multiples d'un même fichier sont exclus.
pub fn find(tree: &Tree, root: u32, min_size: u64, threads: usize, progress: &Progress) -> io::Result<Vec<DupeGroup>> {
    let min = min_size.max(1);
    let mut cand: Vec<(u64, u32)> = vec![];
    let mut stack = vec![root];
    while let Some(i) = stack.pop() {
        let n = &tree.nodes[i as usize];
        if n.is_dir() {
            stack.extend(tree.children(i));
        } else if n.logical >= min && !n.has(F_CLOUD | F_LINK | F_HARDLINK | F_META | F_DELETED) {
            cand.push((n.logical, i));
        }
    }
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().map_err(io::Error::other)?;
    pool.install(|| {
        cand.par_sort_unstable();
        // Étape 2 : les extrémités suffisent à écarter la plupart des fichiers de même taille.
        let same_size: Vec<(u64, u32)> = cand.chunk_by(|a, b| a.0 == b.0).filter(|g| g.len() > 1).flatten().copied().collect();
        progress.total.store(same_size.iter().map(|c| c.0.min(2 * EDGE)).sum(), Relaxed);
        let edges = hash_all(tree, &same_size, progress, edge_hash);
        // Étape 3 : contenu entier, sauf si les extrémités couvrent déjà tout le fichier.
        let (mut done, mut todo) = (vec![], vec![]);
        for g in groups(&edges) {
            if g[0].0 <= 2 * EDGE { &mut done } else { &mut todo }.extend_from_slice(g);
        }
        let todo: Vec<(u64, u32)> = todo.iter().map(|&(s, _, i)| (s, i)).collect();
        progress.total.fetch_add(todo.iter().map(|c| c.0).sum(), Relaxed);
        done.extend(hash_all(tree, &todo, progress, full_hash));
        if progress.cancelled() {
            return Err(crate::scan::cancelled_error());
        }
        done.par_sort_unstable();
        let mut out: Vec<DupeGroup> =
            groups(&done).map(|g| DupeGroup { size: g[0].0, files: g.iter().map(|x| x.2).collect() }).collect();
        out.sort_by_key(|g| std::cmp::Reverse(g.wasted()));
        Ok(out)
    })
}

fn groups(v: &[(u64, Hash, u32)]) -> impl Iterator<Item = &[(u64, Hash, u32)]> {
    v.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)).filter(|g| g.len() > 1)
}

type Hasher = fn(&mut File, u64, &Progress) -> io::Result<Hash>;

fn hash_all(tree: &Tree, files: &[(u64, u32)], progress: &Progress, h: Hasher) -> Vec<(u64, Hash, u32)> {
    let mut v: Vec<_> = files
        .par_iter()
        .with_max_len(1)
        .filter_map(|&(size, i)| {
            if progress.cancelled() {
                return None;
            }
            // Illisible, ou modifié depuis l'analyse : jamais annoncé comme doublon.
            let mut f = open(&tree.path(i)).ok()?;
            let meta = f.metadata().ok()?;
            if meta.len() != size {
                return None;
            }
            let hash = h(&mut f, size, progress).ok();
            // Notre lecture n'est pas une utilisation : sous Windows, la date d'accès est remise en place.
            #[cfg(windows)]
            if let Ok(t) = meta.accessed() {
                let _ = f.set_times(std::fs::FileTimes::new().set_accessed(t));
            }
            Some((size, hash?, i))
        })
        .collect();
    v.par_sort_unstable();
    v
}

#[cfg(not(windows))]
fn open(p: &std::path::Path) -> io::Result<File> {
    File::open(p)
}

#[cfg(windows)]
fn open(p: &std::path::Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const READ: u32 = 0x8000_0000;
    const WRITE_ATTRIBUTES: u32 = 0x100;
    File::options().access_mode(READ | WRITE_ATTRIBUTES).open(p).or_else(|_| File::open(p))
}

fn edge_hash(f: &mut File, size: u64, progress: &Progress) -> io::Result<Hash> {
    let mut buf = vec![0u8; size.min(2 * EDGE) as usize];
    if size <= 2 * EDGE {
        f.read_exact(&mut buf)?;
    } else {
        let (a, b) = buf.split_at_mut(EDGE as usize);
        f.read_exact(a)?;
        f.seek(SeekFrom::Start(size - EDGE))?;
        f.read_exact(b)?;
    }
    progress.done.fetch_add(buf.len() as u64, Relaxed);
    Ok(*blake3::hash(&buf).as_bytes())
}

fn full_hash(f: &mut File, size: u64, progress: &Progress) -> io::Result<Hash> {
    let mut buf = vec![0u8; 1 << 20];
    let mut h = blake3::Hasher::new();
    let mut left = size;
    while left > 0 {
        if progress.cancelled() {
            return Err(crate::scan::cancelled_error());
        }
        let n = left.min(buf.len() as u64) as usize;
        f.read_exact(&mut buf[..n])?;
        h.update(&buf[..n]);
        progress.done.fetch_add(n as u64, Relaxed);
        left -= n as u64;
    }
    Ok(*h.finalize().as_bytes())
}
