//! Lecture directe de la MFT (Master File Table) NTFS.
//!
//! La table décrit tous les fichiers du volume : la lire d'un trait évite d'ouvrir chaque dossier.
//! Elle est découpée en blocs de taille fixe, lus et décodés par tous les cœurs, même quand elle
//! n'est pas fragmentée. Le module ne dépend pas de Windows : il lit aussi une image disque.
//!
//! Toutes les valeurs lues sur le disque sont considérées comme non fiables et bornées.
use crate::assemble::{Entry, Part, Root};
use crate::names::{filetime_to_unix, last_day, push_wtf8, DAY_UNKNOWN};
use crate::scan::{Progress, Raw};
use crate::tree::*;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;

const ROOT: u32 = 5;
const FIRST_USER: u32 = 16;
const CHUNK: usize = 4 << 20;
const ALIGN: usize = 4096;
const REF_MASK: u64 = (1 << 48) - 1;

pub const TAG_WOF: u32 = 0x8000_0017;

/// Indicateurs d'un élément à partir des attributs Windows et de l'étiquette de point d'analyse.
pub fn entry_flags(is_dir: bool, attr: u32, tag: u32) -> u16 {
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA: u32 = 0x40_0000;
    const HIDDEN: u32 = 2;
    const SYSTEM: u32 = 4;
    let mut f = if is_dir { F_DIR } else { 0 };
    // Windows pose aussi « système » sur de simples dossiers à icône personnalisée : on exige alors « caché ».
    if attr & SYSTEM != 0 && (!is_dir || attr & HIDDEN != 0) {
        f |= F_SYSTEM;
    }
    // Bit « name surrogate » : lien, jonction, point de montage. Les dossiers OneDrive ne l'ont pas.
    if tag & 0x2000_0000 != 0 {
        f |= F_LINK;
    }
    // Le bit RECALL_ON_OPEN réutilise une valeur interne (EA) dans la MFT : il n'est pris que hors dossier.
    if !is_dir && attr & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA) != 0 {
        f |= F_CLOUD;
    }
    f
}

fn bad(m: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, m)
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().unwrap()))
}
fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().unwrap()))
}
fn u64_at(b: &[u8], o: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(o..o + 8)?.try_into().unwrap()))
}

/// Tampon aligné sur une page, exigé par les lectures sans cache.
struct Buf {
    raw: Vec<u8>,
    off: usize,
    len: usize,
}
impl Buf {
    fn new(len: usize) -> Self {
        let raw = vec![0u8; len + ALIGN];
        let off = raw.as_ptr().align_offset(ALIGN);
        Self { raw, off, len }
    }
    fn get(&mut self) -> &mut [u8] {
        &mut self.raw[self.off..self.off + self.len]
    }
}

fn read_at(f: &File, mut buf: &mut [u8], mut off: u64) -> io::Result<()> {
    while !buf.is_empty() {
        #[cfg(unix)]
        let r = std::os::unix::fs::FileExt::read_at(f, buf, off);
        #[cfg(windows)]
        let r = std::os::windows::fs::FileExt::seek_read(f, buf, off);
        match r {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                buf = &mut buf[n..];
                off += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn open(dev: &Path) -> io::Result<File> {
    let mut o = File::options();
    o.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
        o.custom_flags(FILE_FLAG_NO_BUFFERING);
    }
    o.open(dev)
}

#[derive(Debug, Clone, Copy)]
struct Geometry {
    cluster: u64,
    record: usize,
    mft_lcn: u64,
    size: u64,
}

fn parse_boot(b: &[u8]) -> io::Result<Geometry> {
    if b.get(3..11) != Some(b"NTFS    ") {
        return Err(bad(crate::lang::tr("ce volume n'est pas au format NTFS", "this volume is not NTFS")));
    }
    let sector = u16_at(b, 11).unwrap() as u64;
    let spc = match b[13] {
        n @ 1..=128 => n as u64,
        n @ 244..=255 => 1 << (256 - n as u32),
        _ => 0,
    };
    let cluster = sector * spc;
    let per_rec = b[0x40] as i8;
    let record = if per_rec > 0 { per_rec as u64 * cluster } else { 1u64 << (-(per_rec as i32)).min(31) };
    if !sector.is_power_of_two() || !(256..=4096).contains(&sector) || !cluster.is_power_of_two() || cluster > 2 << 20
        || !record.is_power_of_two() || !(512..=65536).contains(&record)
    {
        return Err(bad(crate::lang::tr("secteur d'amorçage NTFS incohérent", "inconsistent NTFS boot sector")));
    }
    Ok(Geometry {
        cluster,
        record: record as usize,
        mft_lcn: u64_at(b, 0x30).unwrap(),
        size: u64_at(b, 0x28).unwrap().saturating_mul(sector),
    })
}

/// Vérifie un enregistrement et restaure les fins de secteur. `false` : à ignorer.
fn fixup(r: &mut [u8]) -> bool {
    if r.get(..4) != Some(b"FILE") {
        return false;
    }
    let off = u16_at(r, 4).unwrap() as usize;
    let count = u16_at(r, 6).unwrap() as usize;
    if off % 2 != 0 || off < 0x28 || count != r.len() / 512 + 1 || off + 2 * count > r.len() {
        return false;
    }
    let usn = [r[off], r[off + 1]];
    for i in 1..count {
        let end = i * 512 - 2;
        if r[end..end + 2] != usn {
            return false;
        }
        (r[end], r[end + 1]) = (r[off + 2 * i], r[off + 2 * i + 1]);
    }
    true
}

struct Attr<'a> {
    ty: u32,
    b: &'a [u8],
}

impl<'a> Attr<'a> {
    fn non_resident(&self) -> bool {
        self.b[8] != 0
    }
    fn name_len(&self) -> u8 {
        self.b[9]
    }
    fn flags(&self) -> u16 {
        u16_at(self.b, 12).unwrap()
    }
    fn value(&self) -> Option<&'a [u8]> {
        if self.non_resident() {
            return None;
        }
        let len = u32_at(self.b, 16)? as usize;
        let off = u16_at(self.b, 20)? as usize;
        self.b.get(off..off.checked_add(len)?)
    }
    /// Premier morceau d'un attribut non résident : seul à porter les tailles valides.
    fn is_head(&self) -> bool {
        u64_at(self.b, 16) == Some(0)
    }
    fn alloc(&self) -> u64 {
        // Compressé ou creux : la taille réellement occupée est en 0x40.
        let sparse = self.flags() & 0x80FF != 0 && u16_at(self.b, 0x20).is_some_and(|o| o >= 0x48);
        u64_at(self.b, if sparse { 0x40 } else { 0x28 }).unwrap_or(0)
    }
    fn size(&self) -> u64 {
        u64_at(self.b, 0x30).unwrap_or(0)
    }
    fn runs(&self) -> &'a [u8] {
        u16_at(self.b, 0x20).and_then(|o| self.b.get(o as usize..)).unwrap_or(&[])
    }
}

fn attrs(r: &[u8]) -> impl Iterator<Item = Attr<'_>> {
    let mut o = u16_at(r, 0x14).unwrap() as usize;
    std::iter::from_fn(move || {
        let ty = u32_at(r, o)?;
        let len = u32_at(r, o + 4)? as usize;
        if ty == u32::MAX || len < 24 {
            return None;
        }
        let b = r.get(o..o + len)?;
        o += len;
        Some(Attr { ty, b })
    })
}

/// Suite de fragments (cluster de départ ou None si creux, longueur en clusters).
type Runs = Vec<(Option<u64>, u64)>;

fn parse_runs(mut b: &[u8], out: &mut Runs) -> Option<()> {
    let mut lcn = 0i64;
    loop {
        let (&h, rest) = b.split_first()?;
        if h == 0 {
            return Some(());
        }
        let (nl, no) = ((h & 15) as usize, (h >> 4) as usize);
        if nl == 0 || nl > 8 || no > 8 || rest.len() < nl + no {
            return None;
        }
        let mut len = [0u8; 8];
        len[..nl].copy_from_slice(&rest[..nl]);
        let len = u64::from_le_bytes(len);
        if len == 0 || len > 1 << 48 {
            return None;
        }
        if no == 0 {
            out.push((None, len));
        } else {
            let neg = rest[nl + no - 1] & 0x80 != 0;
            let mut d = [if neg { 0xFF } else { 0 }; 8];
            d[..no].copy_from_slice(&rest[nl..nl + no]);
            lcn = lcn.checked_add(i64::from_le_bytes(d))?;
            out.push((Some(u64::try_from(lcn).ok()?), len));
        }
        b = &rest[nl + no..];
    }
}

/// Position d'octets logiques d'un fichier sur le volume.
struct Extents {
    list: Vec<(u64, u64, u64)>, // (début logique, début disque, longueur) en octets
}

impl Extents {
    fn new(runs: &Runs, cluster: u64) -> io::Result<Self> {
        let mut at = 0u64;
        let mut list = vec![];
        for &(lcn, len) in runs {
            let lcn = lcn.ok_or_else(|| bad(crate::lang::tr("MFT creuse", "sparse MFT")))?;
            let over = || bad(crate::lang::tr("fragment MFT hors limites", "MFT fragment out of bounds"));
            let len = len.checked_mul(cluster).ok_or_else(over)?;
            list.push((at, lcn.checked_mul(cluster).ok_or_else(over)?, len));
            at = at.checked_add(len).ok_or_else(over)?;
        }
        Ok(Self { list })
    }
    fn len(&self) -> u64 {
        self.list.last().map_or(0, |r| r.0 + r.2)
    }
    /// Lit `buf` à la position logique `off`, à travers les fragments.
    fn read(&self, f: &File, mut buf: &mut [u8], mut off: u64) -> io::Result<()> {
        let mut i = self.list.partition_point(|r| r.0 + r.2 <= off);
        while !buf.is_empty() {
            let &(log, disk, len) = self.list.get(i).ok_or_else(|| bad(crate::lang::tr("lecture au-delà de la MFT", "read past the end of the MFT")))?;
            let n = (log + len - off).min(buf.len() as u64) as usize;
            let (a, b) = buf.split_at_mut(n);
            read_at(f, a, disk + (off - log))?;
            buf = b;
            off += n as u64;
            i += 1;
        }
        Ok(())
    }
}

/// Localise toute la MFT, y compris quand elle est assez fragmentée pour déborder de son premier enregistrement.
fn locate_mft(f: &File, g: &Geometry) -> io::Result<(Extents, u64)> {
    // Les lectures brutes doivent être alignées sur les secteurs : on lit toujours des unités de 4 Kio au moins.
    let unit = g.record.max(ALIGN);
    let mut buf = Buf::new(unit);
    let base = g.mft_lcn.checked_mul(g.cluster).ok_or_else(|| bad(crate::lang::tr("position de la MFT hors limites", "MFT position out of bounds")))?;
    read_at(f, buf.get(), base)?;
    let rec = &mut buf.get()[..g.record];
    if !fixup(rec) {
        return Err(bad(crate::lang::tr("premier enregistrement MFT illisible", "unreadable first MFT record")));
    }
    let mut runs = Runs::new();
    let mut size = 0;
    let mut list = None;
    for a in attrs(rec) {
        if a.ty == 0x80 && a.name_len() == 0 && a.non_resident() && a.is_head() {
            parse_runs(a.runs(), &mut runs).ok_or_else(|| bad(crate::lang::tr("fragments MFT illisibles", "unreadable MFT fragments")))?;
            size = a.size();
        } else if a.ty == 0x20 {
            list = Some(match a.value() {
                Some(v) => v.to_vec(),
                None => {
                    let mut lr = Runs::new();
                    parse_runs(a.runs(), &mut lr).ok_or_else(|| bad(crate::lang::tr("liste d'attributs illisible", "unreadable attribute list")))?;
                    let ex = Extents::new(&lr, g.cluster)?;
                    let n = a.size().min(ex.len()).min(1 << 20) as usize;
                    let mut b = Buf::new(n.next_multiple_of(ALIGN).min(ex.len() as usize));
                    ex.read(f, b.get(), 0)?;
                    b.get()[..n].to_vec()
                }
            });
        }
    }
    if runs.is_empty() || size == 0 {
        return Err(bad(crate::lang::tr("données de la MFT introuvables", "MFT data not found")));
    }
    if let Some(list) = list {
        // Entrées triées par VCN : chaque morceau est décrit dans une zone déjà localisée.
        let mut o = 0;
        while let (Some(ty), Some(len)) = (u32_at(&list, o), u16_at(&list, o + 4)) {
            if len < 26 {
                break;
            }
            let vcn = u64_at(&list, o + 8).unwrap_or(0);
            let rec_no = u64_at(&list, o + 16).unwrap_or(0) & REF_MASK;
            if ty == 0x80 && list.get(o + 6) == Some(&0) && vcn != 0 {
                let ex = Extents::new(&runs, g.cluster)?;
                let pos = rec_no.checked_mul(g.record as u64).ok_or_else(|| bad(crate::lang::tr("référence MFT hors limites", "MFT reference out of bounds")))?;
                let page = pos / unit as u64 * unit as u64;
                let mut b = Buf::new(unit);
                ex.read(f, b.get(), page)?;
                let r = &mut b.get()[(pos - page) as usize..][..g.record];
                let known: u64 = runs.iter().map(|r| r.1).sum();
                let ok = fixup(r)
                    && attrs(r)
                        .find(|a| a.ty == 0x80 && a.name_len() == 0 && a.non_resident() && u64_at(a.b, 16) == Some(vcn))
                        .and_then(|a| parse_runs(a.runs(), &mut runs))
                        .is_some();
                if !ok || known != vcn {
                    return Err(bad(crate::lang::tr("extension de la MFT illisible", "unreadable MFT extension")));
                }
            }
            o += len as usize;
        }
    }
    let ex = Extents::new(&runs, g.cluster)?;
    if ex.len() < size {
        return Err(bad(crate::lang::tr("MFT incomplète", "incomplete MFT")));
    }
    Ok((ex, size))
}

const R_USED: u16 = 1;
const R_DIR: u16 = 2;
const R_NAMED: u16 = 4;
const R_CLOUD: u16 = 8;

/// Ce que l'on retient d'un enregistrement ; une case par numéro d'enregistrement.
#[derive(Clone, Copy, Default)]
struct Rec {
    alloc: u64,
    logical: u64,
    mtime: u32,
    attr: u32,
    tag: u32,
    state: u16,
    /// 0 : inconnu.
    used: u16,
}

impl Rec {
    /// Ajoute la contribution d'un enregistrement d'extension.
    fn merge(&mut self, o: &Rec) {
        self.alloc = self.alloc.saturating_add(o.alloc);
        self.logical = self.logical.max(o.logical);
        self.mtime = self.mtime.max(o.mtime);
        self.attr |= o.attr;
        self.tag |= o.tag;
        self.state |= o.state;
        self.used = self.used.max(o.used);
    }
}

#[derive(Default)]
struct Local {
    part: Part,
    ext: Vec<(u32, Rec)>,
}

fn parse_record(r: &[u8], number: u32, total: u32, slot: &mut Rec, out: &mut Local) {
    let flags = u16_at(r, 0x16).unwrap();
    if flags & 1 == 0 {
        return;
    }
    // Référence complète : une extension de l'enregistrement 0 ($MFT) a un numéro nul mais une séquence non nulle.
    let base = u64_at(r, 0x20).unwrap();
    let (id, primary) = if base == 0 { (number as u64, true) } else { (base & REF_MASK, false) };
    if id >= total as u64 {
        return;
    }
    let id = id as u32;
    let mut rec = Rec::default();
    if primary {
        rec.state = R_USED | if flags & 2 != 0 { R_DIR } else { 0 };
    }
    for a in attrs(r) {
        match a.ty {
            0x10 => {
                if let Some(v) = a.value() {
                    rec.mtime = filetime_to_unix(u64_at(v, 8).unwrap_or(0));
                    rec.attr = u32_at(v, 32).unwrap_or(0);
                    // Création, modification, dernier accès
                    rec.used = last_day([0, 8, 24].map(|o| filetime_to_unix(u64_at(v, o).unwrap_or(0))));
                }
            }
            0x30 => {
                let Some(v) = a.value().filter(|v| v.len() >= 66) else { continue };
                let parent = u64_at(v, 0).unwrap() & REF_MASK;
                // Espace de noms 2 : alias court 8.3, doublon du nom long.
                if v[65] == 2 || parent >= total as u64 || id == ROOT {
                    continue;
                }
                let Some(name) = v.get(66..66 + 2 * v[64] as usize) else { continue };
                let part = &mut out.part;
                let off = part.names.len();
                let len = push_wtf8(name.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])), &mut part.names);
                let ext = part.exts.of_name(&part.names[off..]);
                // `key` porte provisoirement le numéro d'enregistrement.
                part.entries.push(Entry {
                    alloc: 0,
                    logical: 0,
                    parent: parent as u32,
                    key: id,
                    mtime: 0,
                    name_off: off as u32,
                    name_len: len as u16,
                    ext,
                    flags: 0,
                    used_day: 0,
                });
            }
            // Données (tous flux confondus) et index de dossiers. Additionner chaque flux donne sans cas
            // particulier la bonne taille des fichiers compactés, du journal USN, etc.
            0x80 | 0xA0 => {
                if a.non_resident() {
                    // $BadClus:$Bad couvre tout le volume sans rien occuper.
                    if a.is_head() && id != 8 {
                        rec.alloc = rec.alloc.saturating_add(a.alloc());
                    }
                    if a.is_head() && a.ty == 0x80 && a.name_len() == 0 {
                        rec.logical = a.size();
                    }
                } else if a.ty == 0x80 && a.name_len() == 0 {
                    rec.logical = u32_at(a.b, 16).unwrap_or(0) as u64;
                }
            }
            0xC0 => rec.tag = a.value().and_then(|v| u32_at(v, 0)).unwrap_or(0),
            _ => {}
        }
    }
    if primary {
        *slot = rec;
    } else {
        out.ext.push((id, rec));
    }
}

pub fn read_volume(dev: &Path, root_name: Vec<u8>, threads: usize, progress: &Progress) -> io::Result<Raw> {
    let f = open(dev)?;
    let mut boot = Buf::new(ALIGN);
    read_at(&f, boot.get(), 0)?;
    let g = parse_boot(boot.get())?;
    let (extents, size) = locate_mft(&f, &g)?;
    let total = size / g.record as u64;
    if total >= NONE as u64 || total <= ROOT as u64 || size > g.size {
        return Err(bad(crate::lang::tr("nombre d'enregistrements MFT incohérent", "inconsistent number of MFT records")));
    }
    progress.total.store(size, Relaxed);
    let rotational = crate::sys::is_rotational(dev);
    drop(f);

    let threads = if threads > 0 { threads } else { std::thread::available_parallelism().map_or(4, |n| n.get()).min(16) };
    let per_chunk = CHUNK / g.record;
    let mut recs = vec![Rec::default(); total as usize];
    let abort = AtomicBool::new(false);

    // Les blocs sont distribués dans l'ordre du disque. Sur un disque à plateaux, une seule lecture à la fois :
    // les autres threads décodent pendant ce temps.
    let head = Mutex::new(());
    let results: Vec<io::Result<Local>> = {
        let jobs = Mutex::new(recs.chunks_mut(per_chunk).enumerate());
        let work = || -> io::Result<Local> {
            // Une poignée par thread : Windows sérialise les lectures synchrones d'une même poignée.
            let f = open(dev)?;
            let mut buf = Buf::new(CHUNK);
            let mut out = Local::default();
            loop {
                if abort.load(Relaxed) || progress.cancelled() {
                    return Err(crate::scan::cancelled_error());
                }
                let turn = rotational.then(|| head.lock().unwrap());
                let Some((i, slots)) = jobs.lock().unwrap().next() else { return Ok(out) };
                let off = i as u64 * CHUNK as u64;
                // Fin de table arrondie au cluster pour garder une lecture alignée.
                let want = (slots.len() * g.record).next_multiple_of(ALIGN) as u64;
                let len = want.min(extents.len() - off) as usize;
                let data = &mut buf.get()[..len];
                extents.read(&f, data, off)?;
                drop(turn);
                let before = out.part.entries.len();
                for (j, (r, slot)) in data.chunks_exact_mut(g.record).zip(slots.iter_mut()).enumerate() {
                    if fixup(r) {
                        parse_record(r, (i * per_chunk + j) as u32, total as u32, slot, &mut out);
                    }
                }
                progress.files.fetch_add((out.part.entries.len() - before) as u64, Relaxed);
                progress.bytes.fetch_add(slots.iter().map(|s| s.alloc).sum(), Relaxed);
                progress.done.fetch_add((slots.len() * g.record) as u64, Relaxed);
            }
        };
        std::thread::scope(|s| {
            let hs: Vec<_> = (0..threads)
                .map(|_| {
                    s.spawn(|| {
                        let r = work();
                        if r.is_err() {
                            abort.store(true, Relaxed);
                        }
                        r
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        })
    };
    if progress.cancelled() {
        return Err(crate::scan::cancelled_error());
    }
    let mut locals = Vec::with_capacity(threads);
    let mut first_err: Option<io::Error> = None;
    for r in results {
        match r {
            Ok(l) => locals.push(l),
            // Les threads interrompus par ricochet ne masquent pas l'erreur d'origine.
            Err(e) if first_err.as_ref().is_none_or(|f| f.kind() == io::ErrorKind::Interrupted) => first_err = Some(e),
            Err(_) => {}
        }
    }
    if let Some(e) = first_err {
        return Err(e);
    }

    for l in &locals {
        for (id, r) in &l.ext {
            recs[*id as usize].merge(r);
        }
    }
    if recs[ROOT as usize].state & R_DIR == 0 {
        return Err(bad(crate::lang::tr("dossier racine NTFS introuvable", "NTFS root folder not found")));
    }
    for r in recs.iter_mut() {
        // Fichier « à la demande » (OneDrive...) pas entièrement présent sur le disque.
        if r.tag & 0xFFFF_0FFF == 0x9000_001A && r.alloc < r.logical {
            r.state |= R_CLOUD;
        }
    }
    // Complète les entrées une fois tous les enregistrements connus.
    let mut parts = Vec::with_capacity(locals.len());
    for l in locals {
        let mut p = l.part;
        p.entries.retain_mut(|e| {
            let id = e.key;
            let r = &mut recs[id as usize];
            let is_dir = r.state & R_DIR != 0;
            let again = r.state & R_NAMED != 0;
            // Enregistrement libéré, ou dossier à deux noms (impossible sur un volume sain, risque de cycle).
            if r.state & R_USED == 0 || (is_dir && again) {
                return false;
            }
            r.state |= R_NAMED;
            e.flags = entry_flags(is_dir, r.attr & !0x4_0000, r.tag);
            if r.state & R_CLOUD != 0 && !is_dir {
                e.flags |= F_CLOUD;
            }
            if id < FIRST_USER || e.parent == 11 {
                e.flags |= F_META;
            }
            e.mtime = r.mtime;
            e.used_day = if r.used == 0 { DAY_UNKNOWN } else { r.used };
            if again {
                e.flags |= F_HARDLINK;
            } else {
                e.alloc = r.alloc;
            }
            if is_dir {
                e.ext = 0;
            } else {
                e.logical = r.logical;
                e.key = NONE;
            }
            true
        });
        parts.push(p);
    }
    let root = recs[ROOT as usize];
    Ok(Raw {
        parts,
        key_count: total as usize,
        root: Root { key: ROOT, name: root_name, alloc: root.alloc, mtime: root.mtime },
        errors: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_runs() {
        let mut r = vec![];
        // 0x18 clusters en 0x5634, puis -0x10, puis un trou
        parse_runs(&[0x21, 0x18, 0x34, 0x56, 0x11, 0x08, 0xF0, 0x01, 0x04, 0x00], &mut r).unwrap();
        assert_eq!(r, vec![(Some(0x5634), 0x18), (Some(0x5624), 8), (None, 4)]);
        for bad in [&[0x21u8, 0x18][..], &[0x11, 0x00, 0x01, 0x00], &[0x11, 0x01, 0x80, 0], &[]] {
            assert!(parse_runs(bad, &mut vec![]).is_none());
        }
    }

    #[test]
    fn garbage_never_panics() {
        // Enregistrements aléatoires mais porteurs d'un en-tête plausible.
        let mut x = 0x1234_5678_9ABC_DEFFu64;
        let mut rnd = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for _ in 0..20_000 {
            let mut r: Vec<u8> = (0..128).flat_map(|_| rnd().to_le_bytes()).collect();
            r[..8].copy_from_slice(b"FILE\x30\0\x03\0");
            (r[0x14], r[0x15]) = (0x38, 0);
            r[0x16] |= 1;
            r[0x20..0x28].fill(0);
            for (o, ty) in [(0x38, [0x10u32, 0x30, 0x80, 0xC0][rnd() as usize % 4]), (0x98, 0x80)] {
                r[o..o + 4].copy_from_slice(&ty.to_le_bytes());
                r[o + 4..o + 8].copy_from_slice(&0x60u32.to_le_bytes());
                r[o + 8] &= 1;
                r[o + 20..o + 24].copy_from_slice(&[(rnd() % 0x60) as u8, 0, 0, 0]);
            }
            let (a, b) = (r[0x30], r[0x31]);
            for e in [510, 1022] {
                (r[e], r[e + 1]) = (a, b);
            }
            assert!(fixup(&mut r));
            parse_record(&r, 40, 100, &mut Rec::default(), &mut Local::default());
        }
    }
}
