//! Fabrique d'images NTFS minimales : uniquement ce que lit le moteur (amorçage + MFT).
use std::fs::File;
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

pub const REC: usize = 1024;
const CLUSTER: u64 = 4096;

pub struct Image {
    pub files: u32,
    pub per_dir: u32,
    /// Nombre de fragments de la MFT.
    pub fragments: u32,
    /// Déporter les fragments suivants dans un enregistrement d'extension, comme sur un vieux volume.
    pub overflow: bool,
}

#[derive(Default, Debug, PartialEq)]
pub struct Expected {
    pub files: u32,
    pub dirs: u32,
    pub logical: u64,
    pub alloc: u64,
}

fn attr(ty: u32, value: &[u8]) -> Vec<u8> {
    let len = (24 + value.len()).next_multiple_of(8);
    let mut a = vec![0u8; len];
    a[..4].copy_from_slice(&ty.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
    a[20] = 24;
    a[24..24 + value.len()].copy_from_slice(value);
    a
}

fn data_nr(vcn: u64, runs: &[u8], alloc: u64, size: u64) -> Vec<u8> {
    let len = (0x40 + runs.len()).next_multiple_of(8);
    let mut a = vec![0u8; len];
    a[..4].copy_from_slice(&0x80u32.to_le_bytes());
    a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
    a[8] = 1;
    a[0x10..0x18].copy_from_slice(&vcn.to_le_bytes());
    a[0x20] = 0x40;
    a[0x28..0x30].copy_from_slice(&alloc.to_le_bytes());
    a[0x30..0x38].copy_from_slice(&size.to_le_bytes());
    a[0x40..0x40 + runs.len()].copy_from_slice(runs);
    a
}

fn std_info() -> Vec<u8> {
    let mut v = [0u8; 48];
    v[8..16].copy_from_slice(&((1_700_000_000u64 + 11_644_473_600) * 10_000_000).to_le_bytes());
    attr(0x10, &v)
}

fn file_name(parent: u32, name: &str) -> Vec<u8> {
    let w: Vec<u16> = name.encode_utf16().collect();
    let mut v = vec![0u8; 66];
    v[..8].copy_from_slice(&(parent as u64 | 1 << 48).to_le_bytes());
    v[64] = w.len() as u8;
    v[65] = 1;
    w.iter().for_each(|c| v.extend(c.to_le_bytes()));
    attr(0x30, &v)
}

fn record(flags: u16, base: u64, attrs: &[Vec<u8>]) -> [u8; REC] {
    let mut r = [0u8; REC];
    r[..4].copy_from_slice(b"FILE");
    (r[4], r[6]) = (0x30, 3);
    r[0x10] = 1;
    r[0x14] = 0x38;
    r[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
    r[0x20..0x28].copy_from_slice(&base.to_le_bytes());
    let mut o = 0x38;
    for a in attrs {
        r[o..o + a.len()].copy_from_slice(a);
        o += a.len();
    }
    r[o..o + 4].copy_from_slice(&[0xFF; 4]);
    // Protection de fin de secteur
    (r[0x30], r[0x31]) = (7, 0);
    for s in 1..3 {
        let e = s * 512 - 2;
        (r[0x30 + 2 * s], r[0x31 + 2 * s]) = (r[e], r[e + 1]);
        (r[e], r[e + 1]) = (7, 0);
    }
    r
}

fn encode_runs(runs: &[(u64, u64)]) -> Vec<u8> {
    let (mut out, mut prev) = (vec![], 0i64);
    for &(lcn, len) in runs {
        out.push(0x84);
        out.extend(&(len as u32).to_le_bytes());
        out.extend((lcn as i64 - prev).to_le_bytes());
        prev = lcn as i64;
    }
    out.push(0);
    out
}

pub fn write(path: &Path, im: &Image) -> io::Result<Expected> {
    let dirs = im.files.div_ceil(im.per_dir);
    let total = (16 + dirs + im.files).next_multiple_of(4 * im.fragments);
    let mft_bytes = total as u64 * REC as u64;
    let clusters = mft_bytes / CLUSTER;
    let per = clusters / im.fragments as u64;
    // Fragments écrits à l'envers sur le disque, séparés par un trou.
    let runs: Vec<(u64, u64)> = (0..im.fragments as u64).map(|i| (16 + (im.fragments as u64 - 1 - i) * (per + 4), per)).collect();
    let mut f = BufWriter::with_capacity(1 << 20, File::create(path)?);
    let size = (16 + im.fragments as u64 * (per + 4) + 16) * CLUSTER;
    f.get_ref().set_len(size)?;

    let mut boot = [0u8; 512];
    boot[3..11].copy_from_slice(b"NTFS    ");
    (boot[12], boot[13]) = (2, 8);
    boot[0x28..0x30].copy_from_slice(&(size / 512).to_le_bytes());
    boot[0x30..0x38].copy_from_slice(&runs[0].0.to_le_bytes());
    boot[0x40] = 0xF6;
    f.write_all(&boot)?;

    let mut exp = Expected { files: im.files + 1, dirs, logical: mft_bytes, alloc: mft_bytes };
    let mut run = usize::MAX;
    let mut name = String::new();
    for n in 0..total {
        let frag = (n as u64 * REC as u64 / CLUSTER / per) as usize;
        if frag != run {
            run = frag;
            f.seek(SeekFrom::Start(runs[frag].0 * CLUSTER))?;
        }
        name.clear();
        use std::fmt::Write as _;
        let rec = match n {
            0 if im.overflow => {
                // $ATTRIBUTE_LIST : premier fragment ici, le reste dans l'enregistrement 15.
                let mut list = vec![];
                for (vcn, rec) in [(0u64, 0u64), (runs[0].1, 15)] {
                    let mut e = [0u8; 32];
                    (e[0], e[4], e[7]) = (0x80, 32, 26);
                    e[8..16].copy_from_slice(&vcn.to_le_bytes());
                    e[16..24].copy_from_slice(&(rec | 1 << 48).to_le_bytes());
                    list.extend(e);
                }
                let d = data_nr(0, &encode_runs(&runs[..1]), mft_bytes, mft_bytes);
                record(1, 0, &[std_info(), attr(0x20, &list), file_name(5, "$MFT"), d])
            }
            0 => record(1, 0, &[std_info(), file_name(5, "$MFT"), data_nr(0, &encode_runs(&runs), mft_bytes, mft_bytes)]),
            // Les décalages repartent de zéro dans chaque enregistrement d'extension.
            15 if im.overflow => record(1, 1 << 48, &[data_nr(runs[0].1, &encode_runs(&runs[1..]), 0, 0)]),
            5 => record(3, 0, &[std_info(), file_name(5, ".")]),
            _ if n < 16 => record(0, 0, &[]),
            _ if n < 16 + dirs => {
                let d = n - 16;
                write!(name, "dossier_{d}").unwrap();
                let parent = if d == 0 { 5 } else { 16 + (d - 1) / 8 };
                record(3, 0, &[std_info(), file_name(parent, &name)])
            }
            _ if n < 16 + dirs + im.files => {
                let i = n - 16 - dirs;
                write!(name, "fichier numero {i}.{}", ["txt", "dll", "jpg", "log", "rs"][i as usize % 5]).unwrap();
                let size = (i as u64).wrapping_mul(2_654_435_761) % 200_000 + 1000;
                let alloc = size.next_multiple_of(CLUSTER);
                exp.logical += size;
                exp.alloc += alloc;
                let parent = 16 + i / im.per_dir;
                record(1, 0, &[std_info(), file_name(parent, &name), data_nr(0, &encode_runs(&[(1, alloc / CLUSTER)]), alloc, size)])
            }
            _ => record(0, 0, &[]),
        };
        f.write_all(&rec)?;
    }
    f.flush()?;
    Ok(exp)
}
