//! Services du système : volumes, corbeille, élévation.
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Volume {
    pub path: PathBuf,
    pub label: String,
    pub fs: String,
    pub total: u64,
    pub free: u64,
}

pub use imp::*;

/// Supprime définitivement, sans corbeille. Un lien ou une jonction est retiré sans toucher à sa cible.
///
/// Appeler [`crate::advice::check_deletable`] avant.
pub fn destroy(p: &Path) -> io::Result<()> {
    let m = std::fs::symlink_metadata(p)?;
    #[cfg(windows)]
    let (dir, link) = {
        use std::os::windows::fs::MetadataExt;
        const DIRECTORY: u32 = 0x10;
        const REPARSE: u32 = 0x400;
        (m.file_attributes() & DIRECTORY != 0, m.file_attributes() & REPARSE != 0 && m.file_type().is_symlink())
    };
    #[cfg(unix)]
    let (dir, link) = (m.is_dir(), false);
    if dir && link {
        return std::fs::remove_dir(p);
    }
    if dir {
        return std::fs::remove_dir_all(p);
    }
    std::fs::remove_file(p).or_else(|e| {
        let mut perm = m.permissions();
        if !cfg!(windows) || !perm.readonly() {
            return Err(e);
        }
        // Windows refuse de supprimer un fichier en lecture seule.
        #[allow(clippy::permissions_set_readonly_false)]
        perm.set_readonly(false);
        std::fs::set_permissions(p, perm)?;
        std::fs::remove_file(p)
    })
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    pub fn display_root(p: &Path) -> Vec<u8> {
        p.as_os_str().as_bytes().to_vec()
    }

    pub fn volume_device(_: &Path) -> Option<PathBuf> {
        None
    }

    pub fn is_rotational(_: &Path) -> bool {
        false
    }

    /// Numéro du disque physique, s'il est à plateaux.
    pub fn spinning_disk(_: &Path) -> Option<u32> {
        None
    }

    pub fn same_volume(a: &Path, b: &Path) -> bool {
        use std::os::unix::fs::MetadataExt;
        let dev = |p: &Path| std::fs::metadata(p).ok().map(|m| m.dev());
        dev(a) == dev(b)
    }

    /// (total, libre) si `p` est la racine d'un volume.
    pub fn volume_space(p: &Path) -> Option<(u64, u64)> {
        let c = p.canonicalize().ok()?;
        c.parent().is_none_or(|up| !same_volume(up, &c)).then(|| disk_space(&c))?
    }

    pub fn is_elevated() -> bool {
        // SAFETY : appel sans argument.
        unsafe { libc::geteuid() == 0 }
    }

    /// Le système note-t-il l'ouverture des fichiers ? `None` : inconnu.
    pub fn tracks_access() -> Option<bool> {
        None
    }

    pub fn relaunch_elevated(_: &[std::ffi::OsString]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    /// (total, libre) du volume contenant `p`.
    pub fn disk_space(p: &Path) -> Option<(u64, u64)> {
        let c = std::ffi::CString::new(p.as_os_str().as_bytes()).ok()?;
        // SAFETY : structure C initialisée à zéro, chemin terminé par zéro.
        unsafe {
            let mut s: libc::statvfs = std::mem::zeroed();
            (libc::statvfs(c.as_ptr(), &mut s) == 0)
                .then(|| (s.f_blocks as u64 * s.f_frsize as u64, s.f_bavail as u64 * s.f_frsize as u64))
        }
    }

    pub fn volumes() -> Vec<Volume> {
        let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        mounts
            .lines()
            .filter_map(|l| {
                let mut w = l.split(' ');
                let (dev, path, fs) = (w.next()?, w.next()?, w.next()?);
                if !dev.starts_with("/dev/") || !seen.insert(dev.to_owned()) {
                    return None;
                }
                let path = PathBuf::from(path.replace("\\040", " "));
                let (total, free) = disk_space(&path)?;
                path.is_dir().then(|| Volume { label: dev.into(), fs: fs.into(), total, free, path })
            })
            .collect()
    }

    fn run(cmd: &str, args: &[&std::ffi::OsStr]) -> io::Result<()> {
        let out = std::process::Command::new(cmd).args(args).output()?;
        if out.status.success() {
            Ok(())
        } else {
            Err(io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_owned()))
        }
    }

    pub fn move_to_trash(p: &Path) -> io::Result<()> {
        run("gio", &["trash".as_ref(), "--".as_ref(), p.as_os_str()])
    }

    pub fn open_path(p: &Path) -> io::Result<()> {
        run("xdg-open", &[p.as_os_str()])
    }

    pub fn reveal(p: &Path) -> io::Result<()> {
        open_path(p.parent().unwrap_or(p))
    }
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::{OsStr, OsString};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::AsRawHandle;
    use std::path::{Component, Prefix};
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::Ioctl::*;
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain([0]).collect()
    }

    /// Chemin `\\?\`, sans limite de 260 caractères, terminé par zéro.
    pub fn long_path(p: &Path) -> Vec<u16> {
        let mut s = OsString::new();
        if let Some(Component::Prefix(px)) = p.components().next() {
            match px.kind() {
                Prefix::Disk(_) => s.push(r"\\?\"),
                Prefix::UNC(..) => {
                    let w: Vec<u16> = p.as_os_str().encode_wide().skip(2).collect();
                    s.push(r"\\?\UNC\");
                    s.push(OsString::from_wide(&w));
                    return wide(&s);
                }
                _ => {}
            }
        }
        s.push(p.as_os_str());
        wide(&s)
    }

    pub fn display_root(p: &Path) -> Vec<u8> {
        let mut out = vec![];
        crate::names::push_wtf8(p.as_os_str().encode_wide(), &mut out);
        // « C: » seul désigne le dossier courant du lecteur, pas sa racine.
        if out.len() == 2 && out[1] == b':' {
            out.push(b'\\');
        }
        out
    }

    /// Lettre de lecteur si `p` est la racine d'un volume (`C:\`).
    fn drive_letter(p: &Path) -> Option<char> {
        let mut c = p.components();
        let Some(Component::Prefix(px)) = c.next() else { return None };
        let (Prefix::Disk(l) | Prefix::VerbatimDisk(l)) = px.kind() else { return None };
        match (c.next(), c.next()) {
            (None | Some(Component::RootDir), None) => Some(l as char),
            _ => None,
        }
    }

    /// Volume brut à lire pour analyser `p` par sa MFT : seulement pour une racine, avec les droits administrateur.
    pub fn volume_device(p: &Path) -> Option<PathBuf> {
        let l = drive_letter(p)?;
        is_elevated().then(|| format!(r"\\.\{l}:").into())
    }

    /// Disque à plateaux ? Dans le doute, non.
    pub fn is_rotational(dev: &Path) -> bool {
        use std::os::windows::fs::OpenOptionsExt;
        let Ok(f) = std::fs::File::options().access_mode(0).open(dev) else { return false };
        let q = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceSeekPenaltyProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        let mut n = 0;
        // SAFETY : structures C de tailles exactes.
        unsafe {
            let mut d: DEVICE_SEEK_PENALTY_DESCRIPTOR = std::mem::zeroed();
            DeviceIoControl(
                f.as_raw_handle(),
                IOCTL_STORAGE_QUERY_PROPERTY,
                (&raw const q).cast(),
                size_of_val(&q) as u32,
                (&raw mut d).cast(),
                size_of_val(&d) as u32,
                &mut n,
                null_mut(),
            ) != 0
                && d.IncursSeekPenalty
        }
    }

    /// Numéro du disque physique, s'il est à plateaux.
    pub fn spinning_disk(p: &Path) -> Option<u32> {
        use std::os::windows::fs::OpenOptionsExt;
        let dev = PathBuf::from(format!(r"\\.\{}:", drive_letter(p)?));
        if !is_rotational(&dev) {
            return None;
        }
        let f = std::fs::File::options().access_mode(0).open(dev).ok()?;
        let mut n = 0;
        // SAFETY : structure C de taille exacte.
        unsafe {
            let mut d: STORAGE_DEVICE_NUMBER = std::mem::zeroed();
            let ok = DeviceIoControl(
                f.as_raw_handle(),
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                null(),
                0,
                (&raw mut d).cast(),
                size_of_val(&d) as u32,
                &mut n,
                null_mut(),
            );
            (ok != 0).then_some(d.DeviceNumber)
        }
    }

    /// Dans le doute, oui : mieux vaut refuser que compter deux fois.
    pub fn same_volume(_: &Path, _: &Path) -> bool {
        true
    }

    /// (total, libre) si `p` est la racine d'un volume.
    pub fn volume_space(p: &Path) -> Option<(u64, u64)> {
        drive_letter(p).and_then(|_| disk_space(p))
    }

    pub fn is_elevated() -> bool {
        // SAFETY : appel sans argument.
        unsafe { IsUserAnAdmin() != 0 }
    }

    /// Le système note-t-il l'ouverture des fichiers ? `None` : inconnu.
    pub fn tracks_access() -> Option<bool> {
        use windows_sys::Win32::System::Registry::*;
        let key = wide(r"SYSTEM\CurrentControlSet\Control\FileSystem".as_ref());
        let name = wide("NtfsDisableLastAccessUpdate".as_ref());
        let (mut v, mut n) = (0u32, 4u32);
        // SAFETY : chaînes terminées par zéro, tampon de 4 octets annoncé comme tel.
        let r = unsafe {
            RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_DWORD, null_mut(), (&raw mut v).cast(), &mut n)
        };
        // Bit 0 : enregistrement coupé, par l'utilisateur ou par Windows.
        (r == 0).then_some(v & 1 == 0)
    }

    /// Relance le programme avec la demande d'élévation de Windows.
    pub fn relaunch_elevated(args: &[OsString]) -> io::Result<()> {
        let exe = std::env::current_exe()?;
        let mut line = OsString::new();
        for a in args {
            line.push("\"");
            line.push(a);
            // Une barre finale échapperait le guillemet fermant.
            if a.encode_wide().last() == Some(b'\\' as u16) {
                line.push("\\");
            }
            line.push("\" ");
        }
        shell("runas", exe.as_os_str(), Some(&line))
    }

    fn shell(verb: &str, file: &OsStr, args: Option<&OsStr>) -> io::Result<()> {
        let (verb, file) = (wide(verb.as_ref()), wide(file));
        let args = args.map(wide);
        // SAFETY : chaînes terminées par zéro, vivantes pendant l'appel.
        let r = unsafe {
            ShellExecuteW(null_mut(), verb.as_ptr(), file.as_ptr(), args.as_ref().map_or(null(), |a| a.as_ptr()), null(), SW_SHOWNORMAL)
        };
        if r as usize > 32 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub fn disk_space(p: &Path) -> Option<(u64, u64)> {
        let w = long_path(p);
        let (mut total, mut free) = (0, 0);
        // SAFETY : pointeurs valides.
        (unsafe { GetDiskFreeSpaceExW(w.as_ptr(), null_mut(), &mut total, &mut free) } != 0).then_some((total, free))
    }

    pub fn volumes() -> Vec<Volume> {
        // SAFETY : appel sans argument.
        let mask = unsafe { GetLogicalDrives() };
        (0..26u8)
            .filter(|i| mask >> i & 1 != 0)
            .filter_map(|i| {
                let path = PathBuf::from(format!("{}:\\", (b'A' + i) as char));
                let w = wide(path.as_os_str());
                let (mut name, mut fs) = ([0u16; 256], [0u16; 64]);
                // SAFETY : tampons de tailles annoncées.
                let ok = unsafe {
                    GetVolumeInformationW(
                        w.as_ptr(), name.as_mut_ptr(), 256, null_mut(), null_mut(), null_mut(), fs.as_mut_ptr(), 64,
                    )
                };
                if ok == 0 {
                    return None; // lecteur vide
                }
                let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
                let (total, free) = disk_space(&path)?;
                Some(Volume { label: s(&name), fs: s(&fs), total, free, path })
            })
            .collect()
    }

    /// Envoie à la corbeille. Windows demande confirmation si l'élément n'y tient pas,
    /// plutôt que de le détruire en silence.
    pub fn move_to_trash(p: &Path) -> io::Result<()> {
        let mut from: Vec<u16> = p.as_os_str().encode_wide().collect();
        if from.len() >= MAX_PATH as usize {
            return Err(io::Error::other(crate::lang::tr("chemin trop long pour la corbeille de Windows", "path too long for the Windows Recycle Bin")));
        }
        from.extend([0, 0]); // liste terminée par un double zéro
        // SAFETY : structure entièrement initialisée, liste valide pendant l'appel.
        unsafe {
            let mut op: SHFILEOPSTRUCTW = std::mem::zeroed();
            op.wFunc = FO_DELETE;
            op.pFrom = from.as_ptr();
            op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING) as u16;
            let r = SHFileOperationW(&mut op);
            if r != 0 {
                return Err(io::Error::other(crate::tf!("suppression refusée par Windows (code {r:#x})", "deletion refused by Windows (code {r:#x})")));
            }
            if op.fAnyOperationsAborted != 0 {
                return Err(io::Error::new(io::ErrorKind::Interrupted, crate::lang::tr("suppression annulée", "deletion cancelled")));
            }
        }
        Ok(())
    }

    pub fn open_path(p: &Path) -> io::Result<()> {
        shell("open", p.as_os_str(), None)
    }

    pub fn reveal(p: &Path) -> io::Result<()> {
        // Un nom de fichier Windows ne peut pas contenir de guillemet.
        let mut a = OsString::from("/select,\"");
        a.push(p);
        a.push("\"");
        shell("open", "explorer.exe".as_ref(), Some(&a))
    }
}

/// Dossier des préférences et de l'analyse partagée.
pub fn data_dir() -> Option<PathBuf> {
    let var = |v: &str| std::env::var_os(v).filter(|d| !d.is_empty()).map(PathBuf::from);
    if cfg!(windows) {
        Some(var("LOCALAPPDATA").or_else(|| Some(var("USERPROFILE")?.join("AppData").join("Local")))?.join("DirScope"))
    } else {
        Some(var("XDG_DATA_HOME").or_else(|| Some(var("HOME")?.join(".local/share")))?.join("dirscope"))
    }
}

/// L'ordinateur est-il réglé en français ?
pub fn speaks_french() -> bool {
    #[cfg(windows)]
    return unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3FF == 0x0C;
    #[cfg(not(windows))]
    ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.is_empty()).is_some_and(|v| v.starts_with("fr"))
}
