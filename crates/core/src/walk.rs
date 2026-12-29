//! Parcours parallèle des dossiers, pour les systèmes de fichiers sans MFT ou sans droits administrateur.
//!
//! Chaque dossier est une tâche en vol de travail (rayon) ; chaque thread écrit dans sa propre zone.
use crate::assemble::{Entry, Part, Root};
use crate::scan::{Progress, Raw, ScanOptions};
use crate::tree::*;
use rayon::prelude::*;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;

/// Un élément rendu par l'énumération du système.
pub(crate) struct Item<'a> {
    pub name: &'a [u8],
    pub alloc: u64,
    pub logical: u64,
    pub mtime: u32,
    pub flags: u16,
    pub used_day: u16,
    /// Identité du fichier s'il peut avoir plusieurs noms (0 : inutile).
    pub file_id: u64,
    pub descend: bool,
}

#[derive(Default)]
struct Local {
    part: Part,
    links: Vec<(u64, u32)>,
    errors: Vec<u32>,
    sys: imp::Scratch,
}

struct Ctx<'a> {
    locals: Vec<Mutex<Local>>,
    next_key: AtomicU32,
    progress: &'a Progress,
    vol: imp::Volume,
}

pub fn walk(path: &Path, opts: &ScanOptions, progress: &Progress) -> io::Result<Raw> {
    let path = std::path::absolute(path)?;
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    // Les threads attendent surtout le disque : on dépasse le nombre de cœurs.
    let threads = if opts.threads > 0 { opts.threads } else { (cores * 4).clamp(8, 32) };
    let (vol, root_alloc, root_mtime) = imp::Volume::open(&path, opts)?;
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build().map_err(io::Error::other)?;
    let ctx = Ctx {
        locals: (0..threads).map(|_| Mutex::default()).collect(),
        next_key: AtomicU32::new(1),
        progress,
        vol,
    };
    progress.total.store(SHARE, Relaxed);
    pool.scope(|s| visit(&ctx, s, path.clone(), 0, SHARE));
    if progress.cancelled() {
        return Err(crate::scan::cancelled_error());
    }

    let mut locals: Vec<Local> = ctx.locals.into_iter().map(|m| m.into_inner().unwrap()).collect();
    dedupe_links(&mut locals);
    let key_count = ctx.next_key.load(Relaxed) as usize;
    let mut failed: Vec<u32> = locals.iter().flat_map(|l| l.errors.iter().copied()).collect();
    failed.sort_unstable();
    if failed.first() == Some(&0) {
        // La racine elle-même est illisible : c'est un échec, pas un arbre vide.
        std::fs::read_dir(&path)?;
        return Err(io::Error::other(crate::lang::tr("racine illisible", "unreadable root")));
    }
    if !failed.is_empty() {
        locals.par_iter_mut().for_each(|l| {
            for e in l.part.entries.iter_mut().filter(|e| e.key != NONE) {
                if failed.binary_search(&e.key).is_ok() {
                    e.flags |= F_ERROR;
                }
            }
        });
    }
    Ok(Raw {
        parts: locals.into_iter().map(|l| l.part).collect(),
        key_count,
        root: Root { key: 0, name: crate::sys::display_root(&path), alloc: root_alloc, mtime: root_mtime },
        errors: failed.len() as u64,
    })
}

/// Un fichier à plusieurs noms n'occupe le disque qu'une fois : seul le premier garde sa taille allouée.
fn dedupe_links(locals: &mut [Local]) {
    let mut all: Vec<(u64, u32, u32)> = locals
        .iter_mut()
        .enumerate()
        .flat_map(|(p, l)| std::mem::take(&mut l.links).into_iter().map(move |(id, i)| (id, p as u32, i)))
        .collect();
    all.par_sort_unstable();
    for w in all.chunk_by(|a, b| a.0 == b.0).filter(|w| w.len() > 1) {
        let first = locals[w[0].1 as usize].part.entries[w[0].2 as usize];
        for &(_, p, i) in &w[1..] {
            let e = &mut locals[p as usize].part.entries[i as usize];
            // Certains systèmes réseau renvoient des identifiants douteux.
            if e.logical == first.logical && e.mtime == first.mtime {
                e.alloc = 0;
                e.flags |= F_HARDLINK;
            }
        }
    }
}

/// Avancement total. Chaque dossier garde une part égale à celle de ses sous-dossiers et leur distribue le reste :
/// la somme atteint exactement le total, sans connaître la taille d'avance.
const SHARE: u64 = 1 << 60;

fn visit<'s>(ctx: &'s Ctx<'s>, scope: &rayon::Scope<'s>, dir: PathBuf, key: u32, share: u64) {
    if ctx.progress.cancelled() {
        return;
    }
    let mut guard = ctx.locals[rayon::current_thread_index().unwrap()].lock().unwrap();
    let Local { part, links, errors, sys } = &mut *guard;
    let (mut files, mut dirs, mut bytes) = (0, 0, 0);
    let mut subdirs: Vec<(PathBuf, u32)> = vec![];
    let r = imp::list(&dir, &ctx.vol, sys, |it: Item| {
        let child_key = if it.flags & F_DIR == 0 {
            files += 1;
            bytes += it.alloc;
            NONE
        } else {
            dirs += 1;
            let k = ctx.next_key.fetch_add(1, Relaxed);
            if it.descend {
                subdirs.push((imp::join(&dir, it.name), k));
            }
            k
        };
        if it.file_id != 0 {
            links.push((it.file_id, part.entries.len() as u32));
        }
        part.entries.push(Entry {
            alloc: it.alloc,
            logical: it.logical,
            parent: key,
            key: child_key,
            mtime: it.mtime,
            name_off: part.names.len() as u32,
            name_len: it.name.len() as u16,
            ext: if child_key == NONE { part.exts.of_name(it.name) } else { 0 },
            flags: it.flags,
            used_day: it.used_day,
        });
        part.names.extend_from_slice(it.name);
    });
    if r.is_err() {
        errors.push(key);
    }
    drop(guard);
    ctx.progress.files.fetch_add(files, Relaxed);
    ctx.progress.dirs.fetch_add(dirs, Relaxed);
    ctx.progress.bytes.fetch_add(bytes, Relaxed);
    let n = subdirs.len() as u64;
    let each = share / (n + 1);
    ctx.progress.done.fetch_add(share - each * n, Relaxed);
    for (p, k) in subdirs {
        scope.spawn(move |s| visit(ctx, s, p, k, each));
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    #[derive(Default)]
    pub struct Scratch;

    pub struct Volume {
        dev: Option<u64>,
    }

    impl Volume {
        pub fn open(path: &Path, opts: &ScanOptions) -> io::Result<(Self, u64, u32)> {
            let m = std::fs::metadata(path)?;
            if !m.is_dir() {
                return Err(io::Error::new(io::ErrorKind::NotADirectory, crate::lang::tr("ce n'est pas un dossier", "not a folder")));
            }
            Ok((Self { dev: (!opts.cross_device).then_some(m.dev()) }, m.blocks() * 512, m.mtime().max(0) as u32))
        }
    }

    pub fn join(dir: &Path, name: &[u8]) -> PathBuf {
        dir.join(std::ffi::OsStr::from_bytes(name))
    }

    pub fn list(dir: &Path, vol: &Volume, _: &mut Scratch, mut f: impl FnMut(Item)) -> io::Result<()> {
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            // Supprimé entre-temps : rien à compter.
            let Ok(m) = e.metadata() else { continue };
            let is_dir = m.is_dir();
            let mut flags = 0;
            if is_dir {
                flags |= F_DIR;
            } else if m.file_type().is_symlink() {
                flags |= F_LINK;
            }
            f(Item {
                name: e.file_name().as_bytes(),
                alloc: m.blocks() * 512,
                logical: if is_dir { 0 } else { m.size() },
                mtime: m.mtime().clamp(0, u32::MAX as i64) as u32,
                flags,
                used_day: {
                    let secs = |t: i64| t.clamp(0, u32::MAX as i64) as u32;
                    let born = m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
                    crate::names::last_day([secs(m.mtime()), secs(m.atime()), secs(born)])
                },
                // Mélange périphérique + inode ; les fausses égalités sont écartées par taille et date.
                file_id: if !is_dir && m.nlink() > 1 { m.ino() ^ m.dev().rotate_left(48) } else { 0 },
                descend: is_dir && vol.dev.is_none_or(|d| d == m.dev()),
            });
        }
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::names::{filetime_to_unix, last_day, push_wtf8, wtf8_to_wide};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Storage::FileSystem::*;

    // Certains redirecteurs réseau refusent les tampons de plus de 64 Kio.
    const BUF: usize = 64 * 1024;

    pub struct Scratch {
        buf: Vec<u64>,
        name: Vec<u8>,
    }
    impl Default for Scratch {
        fn default() -> Self {
            Self { buf: vec![0; BUF / 8], name: vec![] }
        }
    }

    pub struct Volume {
        hard_links: bool,
    }

    impl Volume {
        pub fn open(path: &Path, _: &ScanOptions) -> io::Result<(Self, u64, u32)> {
            if !std::fs::metadata(path)?.is_dir() {
                return Err(io::Error::new(io::ErrorKind::NotADirectory, crate::lang::tr("ce n'est pas un dossier", "not a folder")));
            }
            let wide = crate::sys::long_path(path);
            let mut root = [0u16; 1024];
            let mut fs_flags = 0;
            // SAFETY : tampons valides, tailles exactes.
            unsafe {
                if GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0 {
                    GetVolumeInformationW(root.as_ptr(), null_mut(), 0, null_mut(), null_mut(), &mut fs_flags, null_mut(), 0);
                }
            }
            const FILE_SUPPORTS_HARD_LINKS: u32 = 0x0040_0000;
            Ok((Self { hard_links: fs_flags & FILE_SUPPORTS_HARD_LINKS != 0 }, 0, 0))
        }
    }

    pub fn join(dir: &Path, name: &[u8]) -> PathBuf {
        dir.join(std::ffi::OsString::from_wide(&wtf8_to_wide(name)))
    }

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY : poignée ouverte par nous, fermée une fois.
            unsafe { CloseHandle(self.0) };
        }
    }

    pub fn list(dir: &Path, vol: &Volume, scratch: &mut Scratch, mut f: impl FnMut(Item)) -> io::Result<()> {
        let wide = crate::sys::long_path(dir);
        // SAFETY : chemin terminé par zéro.
        let h = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY | SYNCHRONIZE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                null_mut(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let h = Handle(h);
        let mut with_id = true;
        let mut first = true;
        loop {
            let class = if with_id { FileIdBothDirectoryInfo } else { FileFullDirectoryInfo };
            // SAFETY : le tampon est aligné sur 8 et sa taille est exacte.
            let ok = unsafe { GetFileInformationByHandleEx(h.0, class, scratch.buf.as_mut_ptr().cast(), BUF as u32) };
            if ok == 0 {
                // SAFETY : lecture du code d'erreur du thread.
                return match unsafe { GetLastError() } {
                    ERROR_NO_MORE_FILES => Ok(()),
                    ERROR_INVALID_PARAMETER | ERROR_NOT_SUPPORTED | ERROR_INVALID_LEVEL if with_id && first => {
                        with_id = false;
                        continue;
                    }
                    e => Err(io::Error::from_raw_os_error(e as i32)),
                };
            }
            first = false;
            let base = scratch.buf.as_ptr().cast::<u8>();
            let mut off = 0usize;
            loop {
                // SAFETY : le système garantit des enregistrements bien formés dans le tampon ;
                // l'en-tête commun aux deux structures est identique jusqu'à EaSize.
                let (hd, id, name) = unsafe {
                    let hd = &*base.add(off).cast::<FILE_FULL_DIR_INFO>();
                    let (id, name) = if with_id {
                        let b = base.add(off).cast::<FILE_ID_BOTH_DIR_INFO>();
                        ((*b).FileId as u64, std::ptr::addr_of!((*b).FileName).cast::<u16>())
                    } else {
                        (0, std::ptr::addr_of!((*hd).FileName).cast::<u16>())
                    };
                    (hd, id, std::slice::from_raw_parts(name, hd.FileNameLength as usize / 2))
                };
                if name != [46] && name != [46, 46] {
                    let attr = hd.FileAttributes;
                    let is_dir = attr & FILE_ATTRIBUTE_DIRECTORY != 0;
                    let tag = if attr & FILE_ATTRIBUTE_REPARSE_POINT != 0 { hd.EaSize } else { 0 };
                    let flags = crate::ntfs::entry_flags(is_dir, attr, tag);
                    let mut alloc = hd.AllocationSize as u64;
                    // Fichier compacté par Windows : l'énumération masque son étiquette et annonce 0 octet occupé.
                    let hidden = alloc == 0 && hd.EndOfFile > 0 && flags & (F_CLOUD | F_LINK) == 0;
                    if (tag == crate::ntfs::TAG_WOF || hidden) && !is_dir {
                        alloc = compressed_size(&join(dir, &{
                            let mut n = vec![];
                            push_wtf8(name.iter().copied(), &mut n);
                            n
                        }))
                        .unwrap_or(alloc);
                    }
                    scratch.name.clear();
                    push_wtf8(name.iter().copied(), &mut scratch.name);
                    f(Item {
                        name: &scratch.name,
                        alloc: if is_dir { 0 } else { alloc },
                        logical: if is_dir { 0 } else { hd.EndOfFile as u64 },
                        mtime: filetime_to_unix(hd.LastWriteTime as u64),
                        flags,
                        used_day: last_day([hd.CreationTime, hd.LastWriteTime, hd.LastAccessTime].map(|t| filetime_to_unix(t as u64))),
                        file_id: if vol.hard_links && !is_dir { id } else { 0 },
                        descend: is_dir && flags & F_LINK == 0,
                    });
                }
                if hd.NextEntryOffset == 0 {
                    break;
                }
                off += hd.NextEntryOffset as usize;
            }
        }
    }

    /// Taille réelle d'un fichier compressé par le système (CompactOS), que l'énumération ne donne pas.
    fn compressed_size(p: &Path) -> Option<u64> {
        debug_assert!(p.as_os_str().encode_wide().all(|c| c != 0));
        let w = crate::sys::long_path(p);
        let mut high = 0;
        // SAFETY : chemin terminé par zéro.
        let low = unsafe { GetCompressedFileSizeW(w.as_ptr(), &mut high) };
        // SAFETY : lecture du code d'erreur du thread.
        if low == u32::MAX && unsafe { GetLastError() } != 0 {
            return None;
        }
        Some((high as u64) << 32 | low as u64)
    }
}
