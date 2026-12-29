//! Point d'entrée : choisit le moteur le plus rapide disponible.
use crate::assemble::{assemble, merge, Part, Root};
use crate::tree::Tree;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Engine {
    /// MFT si possible, sinon parcours des dossiers.
    #[default]
    Auto,
    /// Lecture directe de la table NTFS (volume ou image disque).
    Mft,
    /// Parcours des dossiers.
    Walk,
}

#[derive(Clone, Debug, Default)]
pub struct ScanOptions {
    pub engine: Engine,
    /// 0 : choix automatique.
    pub threads: usize,
    /// Traverser les points de montage (Unix).
    pub cross_device: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Debug)]
pub enum Stage {
    Waiting,
    /// Lecture de la table NTFS : avancement exact.
    Table,
    /// Parcours des dossiers : avancement estimé.
    Folders,
    Building,
    Done,
    Failed,
}

/// Compteurs de progression, mis à jour par lots : aucun coût par fichier.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    /// Avancement : octets de MFT, ou parts de dossiers.
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// Parcours d'un volume entier : octets occupés selon le système, bien plus réguliers que le nombre de dossiers.
    pub expected: AtomicU64,
    stage: AtomicU8,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Relaxed)
    }

    pub fn stage(&self) -> Stage {
        use Stage::*;
        [Waiting, Table, Folders, Building, Done, Failed][self.stage.load(Relaxed) as usize]
    }

    /// Note l'espace occupé si `path` est un volume entier.
    fn expect(&self, path: &Path, opts: &ScanOptions) {
        if let Some((total, free)) = crate::sys::volume_space(path).filter(|_| !opts.cross_device) {
            self.expected.store(total.saturating_sub(free), Relaxed);
        }
    }

    fn enter(&self, s: Stage) {
        self.stage.store(s as u8, Relaxed);
    }

    /// Avancement de 0 à 1. La lecture en vaut 95 %, la construction de l'arbre le reste :
    /// 100 % n'apparaît donc que lorsque tout est prêt.
    pub fn fraction(&self) -> f32 {
        const READ: f64 = 0.95;
        let expected = self.expected.load(Relaxed);
        let (n, total) = match self.stage() {
            Stage::Waiting => return 0.0,
            Stage::Building => return READ as f32,
            Stage::Done | Stage::Failed => return 1.0,
            Stage::Folders if expected > 0 => (&self.bytes, expected),
            _ => (&self.done, self.total.load(Relaxed)),
        };
        ((n.load(Relaxed) as f64 / total.max(1) as f64).min(1.0) * READ) as f32
    }
}

/// Avancement d'ensemble : chaque volume compte pour son espace occupé, à parts égales si l'un d'eux est inconnu.
pub fn overall(all: &[Progress]) -> f32 {
    let weights: Vec<f64> = all.iter().map(|p| p.expected.load(Relaxed) as f64).collect();
    let known = weights.iter().all(|&w| w > 0.0);
    let weight = |i: usize| if known { weights[i] } else { 1.0 };
    let total: f64 = (0..all.len()).map(weight).sum();
    let done: f64 = all.iter().enumerate().map(|(i, p)| p.fraction() as f64 * weight(i)).sum();
    if total > 0.0 { (done / total) as f32 } else { 0.0 }
}

pub fn cancelled_error() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, crate::lang::tr("analyse annulée", "scan cancelled"))
}

#[derive(Debug)]
pub struct ScanReport {
    pub engine: Engine,
    /// Pourquoi la lecture MFT n'a pas servi, en mode automatique.
    pub fallback: Option<String>,
    pub read_time: Duration,
    pub build_time: Duration,
    /// Dossiers illisibles.
    pub errors: u64,
    /// Éléments non rattachés à la racine.
    pub unreachable: u64,
}

/// Sortie commune aux deux moteurs.
pub struct Raw {
    pub parts: Vec<Part>,
    pub key_count: usize,
    pub root: Root,
    pub errors: u64,
}

pub fn scan(path: &Path, opts: &ScanOptions, progress: &Progress) -> io::Result<(Tree, ScanReport)> {
    let r = scan_one(path, opts, progress);
    progress.enter(if r.is_ok() { Stage::Done } else { Stage::Failed });
    r
}

/// Résultat de chaque emplacement, dans l'ordre demandé.
pub type Scans = Vec<(PathBuf, io::Result<ScanReport>)>;

/// Analyse plusieurs emplacements en même temps et réunit les résultats.
///
/// Un emplacement illisible n'empêche pas les autres d'aboutir. `progress` : un suivi par chemin.
pub fn scan_many(paths: &[PathBuf], opts: &ScanOptions, progress: &[Progress]) -> io::Result<(Tree, Scans)> {
    assert_eq!(paths.len(), progress.len());
    check_overlap(paths, opts)?;
    for (path, p) in paths.iter().zip(progress) {
        p.expect(path, opts);
    }
    // Deux partitions d'un même disque à plateaux se liraient au ralenti ensemble : elles passent l'une après l'autre.
    let mut lanes: Vec<(Option<u32>, Vec<usize>)> = vec![];
    for (i, p) in paths.iter().enumerate() {
        let disk = if paths.len() > 1 { crate::sys::spinning_disk(p) } else { None };
        match lanes.iter_mut().find(|l| disk.is_some() && l.0 == disk) {
            Some(l) => l.1.push(i),
            None => lanes.push((disk, vec![i])),
        }
    }
    let mut results: Vec<(usize, io::Result<(Tree, ScanReport)>)> = std::thread::scope(|s| {
        let hs: Vec<_> = lanes
            .iter()
            .map(|(_, lane)| s.spawn(move || lane.iter().map(|&i| (i, scan(&paths[i], opts, &progress[i]))).collect::<Vec<_>>()))
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    if progress.iter().any(|p| p.cancelled()) {
        return Err(cancelled_error());
    }
    results.sort_by_key(|r| r.0);
    if results.iter().all(|r| r.1.is_err()) {
        return Err(results.into_iter().find_map(|r| r.1.err()).unwrap_or_else(|| io::Error::other(crate::lang::tr("aucun emplacement à analyser", "nothing to scan"))));
    }
    let mut trees = vec![];
    let mut scans = vec![];
    for (i, r) in results {
        scans.push((
            paths[i].clone(),
            r.map(|(t, rep)| {
                trees.push(t);
                rep
            }),
        ));
    }
    Ok((Tree::combine(trees)?, scans))
}

/// Un dossier contenu dans un autre emplacement serait compté deux fois.
fn check_overlap(paths: &[PathBuf], opts: &ScanOptions) -> io::Result<()> {
    let real: Vec<PathBuf> = paths.iter().map(|p| p.canonicalize().unwrap_or_else(|_| p.clone())).collect();
    for (i, a) in real.iter().enumerate() {
        for (j, b) in real.iter().enumerate() {
            if i != j && b.starts_with(a) && (a == b || opts.cross_device || crate::sys::same_volume(a, b)) {
                let m = crate::tf!("{} est déjà compris dans {}", "{} is already part of {}", paths[j].display(), paths[i].display());
                return Err(io::Error::new(io::ErrorKind::InvalidInput, m));
            }
        }
    }
    Ok(())
}

fn scan_one(path: &Path, opts: &ScanOptions, progress: &Progress) -> io::Result<(Tree, ScanReport)> {
    let t = Instant::now();
    let mut fallback = None;
    let mut engine = Engine::Walk;
    let mut raw = None;
    if opts.engine != Engine::Walk {
        let source: Option<PathBuf> = match opts.engine {
            Engine::Mft => Some(crate::sys::volume_device(path).unwrap_or_else(|| path.into())),
            _ => crate::sys::volume_device(path),
        };
        if let Some(dev) = source {
            progress.enter(Stage::Table);
            let r = crate::ntfs::read_volume(&dev, crate::sys::display_root(path), opts.threads, progress);
            match r {
                Ok(r) => {
                    engine = Engine::Mft;
                    raw = Some(r);
                }
                Err(e) if opts.engine == Engine::Mft || progress.cancelled() => return Err(e),
                Err(e) => {
                    fallback = Some(e.to_string());
                    for c in [&progress.files, &progress.dirs, &progress.bytes, &progress.done, &progress.total] {
                        c.store(0, Relaxed);
                    }
                }
            }
        }
    }
    let raw = match raw {
        Some(r) => r,
        None => {
            progress.expect(path, opts);
            progress.enter(Stage::Folders);
            crate::walk::walk(path, opts, progress)?
        }
    };
    if progress.cancelled() {
        return Err(cancelled_error());
    }
    progress.enter(Stage::Building);
    let read_time = t.elapsed();
    let t = Instant::now();
    let Raw { parts, key_count, root, errors } = raw;
    let (tree, unreachable) = assemble(merge(parts)?, key_count, root)?;
    Ok((tree, ScanReport { engine, fallback, read_time, build_time: t.elapsed(), errors, unreachable }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overall_follows_the_big_disk() {
        let p = [Progress::default(), Progress::default()];
        assert_eq!(overall(&p), 0.0);
        p[0].enter(Stage::Done);
        // Tailles inconnues : parts égales.
        assert_eq!(overall(&p), 0.5);
        p[0].expected.store(10, Relaxed);
        p[1].expected.store(90, Relaxed);
        assert!((overall(&p) - 0.1).abs() < 1e-6);
        p[1].enter(Stage::Folders);
        p[1].bytes.store(500, Relaxed);
        // Plus d'octets que prévu : jamais 100 % avant la fin.
        assert!((overall(&p) - 0.955).abs() < 1e-6);
        p[1].enter(Stage::Done);
        assert_eq!(overall(&p), 1.0);
        assert_eq!(overall(&[]), 0.0);
    }
}
