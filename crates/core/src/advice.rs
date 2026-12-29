//! Repère les éléments délaissés et évalue le risque de les supprimer.
//!
//! Trois principes :
//! * le système et les logiciels installés sont **protégés** : jamais proposés, jamais supprimables ici ;
//! * un doute profite toujours au fichier (date inconnue = récent, dossier de logiciel = pris en bloc) ;
//! * ce module conseille, il ne supprime rien.
use crate::lang::tr;
use crate::tree::*;
use std::path::Path;

pub const DAY: u64 = 86_400;

pub fn today() -> u16 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| (d.as_secs() / DAY) as u16)
}

/// Où se trouve un élément. L'état se transmet du dossier à ses enfants, sans reconstruire de chemin.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// Racine d'un lecteur.
    Root,
    /// `C:\Users` ou `/home`
    Users,
    Profile,
    AppData,
    AppBranch,
    /// Système ou logiciel installé.
    Protected,
    /// Données d'une application.
    App,
    /// Fichiers temporaires, caches, journaux.
    Temp,
    Downloads,
    Personal,
    /// Dossier synchronisé : supprimer ici supprime partout.
    Synced,
    /// Clés et identifiants (`.ssh`...).
    Secrets,
    Other,
}

fn is(name: &str, list: &[&str]) -> bool {
    list.contains(&name)
}

const CACHES: &[&str] = &[
    "temp", "tmp", "cache", "caches", "code cache", "gpucache", "cacheddata", "shadercache", "dxcache", "crashdumps", "crash reports", "logs",
];

impl Place {
    /// Lieu de l'enfant `name` (en minuscules).
    fn child(self, name: &str, dir: bool, windows: bool) -> Place {
        use Place::*;
        if dir && (name.starts_with(".trash") || name == "$recycle.bin") {
            return Protected;
        }
        match self {
            Protected | Temp | Secrets | Synced => self,
            Root if windows => match name {
                "users" if dir => Users,
                "windows" | "windows.old" | "program files" | "program files (x86)" | "programdata" | "recovery" | "boot" | "efi"
                | "perflogs" | "msocache" | "config.msi" | "documents and settings" | "system volume information" | "inetpub"
                | "bootmgr" | "bootnxt" | "windowsapps" | "wpsystem" => Protected,
                // $Recycle.Bin, $WinREAgent, $MFT..., pagefile.sys, hiberfil.sys
                n if n.starts_with('$') || (!dir && n.ends_with(".sys")) => Protected,
                "temp" | "tmp" if dir => Temp,
                _ => Other,
            },
            Root => match name {
                "home" => Users,
                "tmp" => Temp,
                "mnt" | "media" | "srv" => Other,
                _ => Protected,
            },
            // Modèle des nouveaux profils Windows
            Users if windows && is(name, &["default", "default user", "all users"]) => Protected,
            Users => if dir { Profile } else { Protected },
            Profile => match name {
                "appdata" if windows => AppData,
                n if n.starts_with("ntuser") => Protected,
                ".ssh" | ".gnupg" | ".aws" | ".azure" | ".kube" | ".password-store" => Secrets,
                ".cache" => Temp,
                ".config" | ".local" | ".mozilla" => App,
                "downloads" | "téléchargements" => Downloads,
                n if dir && synced(n) => Synced,
                _ => Personal,
            },
            AppData => if dir { AppBranch } else { Protected },
            AppBranch => match name {
                // Identifiants, profils et applications du Store
                "microsoft" | "packages" | "programs" => Protected,
                n if dir && is(n, CACHES) => Temp,
                _ => App,
            },
            App => if dir && is(name, CACHES) { Temp } else { App },
            Downloads | Personal | Other => match name {
                ".ssh" | ".gnupg" => Secrets,
                n if dir && synced(n) => Synced,
                _ => self,
            },
        }
    }

    /// Dossiers d'organisation : leur contenu peut être trié, pas le dossier lui-même.
    fn is_frame(self, parent: Place) -> bool {
        use Place::*;
        matches!(self, Root | Users | Profile | AppData | AppBranch)
            || matches!(parent, Profile) && matches!(self, Downloads | Temp | Synced | App)
            || matches!(parent, AppBranch) && self == Temp
            || parent == Root && self == Temp
    }
}

fn synced(n: &str) -> bool {
    ["onedrive", "dropbox", "google drive", "mon drive", "icloud", "nextcloud", "kdrive"].iter().any(|p| n.starts_with(p))
}

const FOLDERS: &[&str] = &["desktop", "bureau", "documents", "pictures", "images", "videos", "vidéos", "music", "musique", "favorites", "saved games"];

struct Spot {
    place: Place,
    locked: bool,
}

fn step(p: &Spot, name: &str, dir: bool, system: bool, windows: bool) -> Spot {
    let place = if system { Place::Protected } else { p.place.child(name, dir, windows) };
    let locked = place == Place::Protected || dir && (place.is_frame(p.place) || p.place == Place::Profile && is(name, FOLDERS));
    Spot { place, locked }
}

/// Situe un chemin absolu écrit en toutes lettres. `dir` : le dernier élément est un dossier (faux : nature inconnue).
fn locate(path: &str, dir: bool, windows: bool) -> Spot {
    let low = path.to_lowercase();
    let mut s = low.as_str();
    if windows {
        s = s.strip_prefix(r"\\?\").or(s.strip_prefix(r"\\.\")).unwrap_or(s);
    }
    let unc = windows && (s.starts_with(r"\\") || s.starts_with(r"unc\"));
    let mut it = s.split(|c| c == '/' && !windows || c == '\\' && windows).filter(|c| !c.is_empty());
    if windows {
        // Lecteur, ou serveur et partage
        for _ in 0..if s.starts_with(r"unc\") { 3 } else if unc { 2 } else { 1 } {
            it.next();
        }
    }
    let mut cur = Spot { place: Place::Root, locked: true };
    let mut it = it.peekable();
    while let Some(c) = it.next() {
        let last = it.peek().is_none();
        // La nature du dernier élément est inconnue : on applique la règle la plus stricte.
        let a = step(&cur, c, true, false, windows);
        cur = if last && !dir {
            let b = step(&cur, c, false, false, windows);
            Spot { locked: a.locked || b.locked, place: if b.place == Place::Protected { b.place } else { a.place } }
        } else {
            a
        };
    }
    cur
}

/// Dernier contrôle avant toute suppression, sur le chemin réel (liens et noms courts résolus).
pub fn check_deletable(path: &Path) -> std::io::Result<()> {
    let refuse = || std::io::Error::new(std::io::ErrorKind::PermissionDenied, tr("élément protégé (Windows, logiciel ou dossier d'organisation)", "protected item (Windows, software or standard folder)"));
    // Le lien lui-même serait supprimé, pas sa cible : on ne résout que le dossier parent.
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return Err(refuse()) };
    let real = parent.canonicalize()?.join(name);
    if [path, &real].iter().any(|p| locate(&p.to_string_lossy(), false, cfg!(windows)).locked) {
        return Err(refuse());
    }
    // Emplacements déclarés par le système, même déplacés sur un autre lecteur.
    for v in ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"] {
        if let Some(d) = std::env::var_os(v).and_then(|d| Path::new(&d).canonicalize().ok()) {
            if cfg!(windows) && (real.starts_with(&d) || d.starts_with(&real)) {
                return Err(refuse());
            }
        }
    }
    Ok(())
}

fn spot_of(tree: &Tree, i: u32) -> Spot {
    let mut chain = vec![];
    let mut k = i;
    let roots = tree.roots();
    while !roots.contains(&k) {
        chain.push(k);
        k = tree.nodes[k as usize].parent;
    }
    let mut cur = locate(&tree.display_name(k), true, cfg!(windows));
    for &c in chain.iter().rev() {
        let n = &tree.nodes[c as usize];
        cur = step(&cur, &tree.display_name(c).to_lowercase(), n.is_dir(), n.has(F_SYSTEM | F_META), cfg!(windows));
    }
    cur
}

pub fn is_protected(tree: &Tree, i: u32) -> bool {
    i == 0 || tree.roots().contains(&i) || spot_of(tree, i).locked
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, PartialOrd, Ord)]
pub enum Risk {
    Low,
    Check,
    High,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Temp,
    Installer,
    Download,
    AppData,
    Software,
    Project,
    Personal,
    Synced,
    Other,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Temp => tr("Temporaire ou cache", "Temporary or cache"),
            Kind::Installer => tr("Installateur ou archive", "Installer or archive"),
            Kind::Download => tr("Téléchargement", "Download"),
            Kind::AppData => tr("Données d'application", "Application data"),
            Kind::Software => tr("Logiciel ou jeu", "Software or game"),
            Kind::Project => tr("Projet", "Project"),
            Kind::Personal => tr("Fichier personnel", "Personal file"),
            Kind::Synced => tr("Dossier synchronisé", "Synced folder"),
            Kind::Other => tr("Divers", "Other"),
        }
    }

    pub fn advice(self) -> &'static str {
        match self {
            Kind::Temp => tr("Recréé au besoin par les logiciels. Fermez-les avant de supprimer.", "Recreated by software when needed. Close it before deleting."),
            Kind::Installer => tr("Se retélécharge en général. Vérifiez qu'il ne s'agit pas de votre seule copie.", "Can usually be downloaded again. Make sure it is not your only copy."),
            Kind::Download => tr("Vérifiez que vous n'en avez plus besoin.", "Make sure you no longer need it."),
            Kind::AppData => tr("Réglages ou sauvegardes d'un logiciel. À garder si vous l'utilisez encore.", "Settings or saved data of a program. Keep it if you still use it."),
            Kind::Software => tr("Désinstallez-le plutôt depuis les paramètres de Windows, le Store ou son lanceur de jeux.", "Better uninstalled from Windows Settings, the Store or its game launcher."),
            Kind::Project => tr("Contient un historique Git. Vérifiez que tout est envoyé en ligne.", "Contains a Git history. Make sure everything has been pushed."),
            Kind::Personal => tr("Un souvenir ou un document ancien n'est pas forcément inutile. Pensez à le sauvegarder.", "An old memory or document is not necessarily useless. Consider backing it up."),
            Kind::Synced => tr("La suppression s'applique aussi en ligne et sur vos autres appareils.", "Deleting it also deletes it online and on your other devices."),
            Kind::Other => tr("Ouvrez-le pour vérifier avant de supprimer.", "Open it to check before deleting."),
        }
    }
}

/// Ce qu'il faut savoir avant de supprimer un élément.
#[derive(Clone, Debug)]
pub struct Advice {
    pub kind: Kind,
    pub risk: Risk,
    /// Jours depuis le dernier signe d'activité ; `None` si inconnu.
    pub idle: Option<u16>,
    /// Fichiers au nom ou au format sensible, et le premier trouvé.
    pub sensitive: u32,
    pub example: Option<u32>,
    pub cloud: u32,
    /// Fichiers marqués « système » par Windows.
    pub system: u32,
    /// Dossiers illisibles : leur contenu, donc leur âge, est inconnu.
    pub unreadable: u32,
}

#[derive(Clone, Debug)]
pub struct Suggestion {
    pub node: u32,
    /// Indice d'abandon, de 1 à 100.
    pub index: u8,
    pub advice: Advice,
}

const SECRET_EXT: &[&str] = &[
    "kdbx", "kdb", "key", "pem", "ppk", "pfx", "p12", "ovpn", "gpg", "asc", "keystore", "jks", "wallet", "pst", "ost", "bek", "rdp",
];
/// Mots entiers.
const SECRET_WORDS: &[&str] = &[
    "rib", "iban", "cni", "cv", "mdp", "secret", "secrets", "wallet", "seed", "backup", "rsa", "ed25519", "cerfa", "urssaf", "kbis", "bail",
];
/// Débuts de mot.
const SECRET_STEMS: &[&str] = &[
    "password", "motdepasse", "passeport", "passport", "identit", "impot", "facture", "invoice", "contrat", "contract", "salaire", "payslip",
    "banque", "bank", "releve", "diplome", "testament", "notaire", "assurance", "ordonnance", "medical", "credential", "sauvegarde", "bitlocker",
];

fn sensitive(name: &str, ext: &str) -> bool {
    if is(ext, SECRET_EXT) {
        return true;
    }
    let plain: String = name
        .chars()
        .map(|c| match c {
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'à' | 'â' => 'a',
            'ô' => 'o',
            'î' | 'ï' => 'i',
            'û' | 'ù' => 'u',
            'ç' => 'c',
            c => c,
        })
        // Accents séparés, fréquents dans les fichiers venus de macOS
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect();
    plain.contains("mot de passe")
        || plain.contains("bulletin de")
        || plain
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .any(|w| is(w, SECRET_WORDS) || SECRET_STEMS.iter().any(|s| w.starts_with(s)))
}

const INSTALLERS: &[&str] = &["exe", "msi", "msix", "iso", "zip", "rar", "7z", "cab", "dmg", "deb", "rpm", "gz", "xz", "img", "appx"];
/// Documents dont le nom mérite d'être examiné ; ailleurs (code, images de jeu...) le nom ne veut rien dire.
const DOCS: &[&str] = &[
    "pdf", "doc", "docx", "odt", "xls", "xlsx", "ods", "csv", "txt", "rtf", "jpg", "jpeg", "png", "heic", "tif", "tiff", "zip", "rar", "7z", "eml",
    "msg", "db", "dat", "sql", "bak", "json", "",
];

/// Formats de photos et de documents : majoritaires, ils signalent un dossier personnel où qu'il soit rangé.
const MINE: &[&str] = &[
    "jpg", "jpeg", "heic", "raw", "cr2", "cr3", "nef", "arw", "dng", "orf", "rw2", "psd", "doc", "docx", "odt", "xls", "xlsx", "ods", "ppt", "pptx", "pdf",
];

/// Fichiers dont le nom ne doit pas sortir de l'ordinateur : documents au nom sensible, clés, contenu de `.ssh`…
/// Volontairement plus large que l'avertissement avant suppression : un nom masqué à tort ne coûte rien.
pub(crate) fn private_names(tree: &Tree) -> Vec<bool> {
    let mut out = vec![false; tree.nodes.len()];
    let mut stack: Vec<(u32, bool)> = tree.roots().map(|r| (r, spot_of(tree, r).place == Place::Secrets)).collect();
    while let Some((dir, secret)) = stack.pop() {
        for c in tree.children(dir) {
            let n = &tree.nodes[c as usize];
            if n.is_dir() {
                let vault = [&b".ssh"[..], b".gnupg", b".aws", b".azure", b".kube", b".password-store"].contains(&tree.name(c));
                stack.push((c, secret || vault));
                continue;
            }
            let ext = tree.ext_name(n.ext);
            out[c as usize] = secret || (is(&ext, SECRET_EXT) || is(&ext, DOCS)) && sensitive(&tree.display_name(c).to_lowercase(), &ext);
        }
    }
    out
}

fn has_child(tree: &Tree, dir: u32, f: impl Fn(&str, &Node, u32) -> bool) -> bool {
    tree.children(dir).any(|c| f(&tree.ext_name(tree.nodes[c as usize].ext), &tree.nodes[c as usize], c))
}

/// Dossier à prendre en bloc : retirer un seul de ses fichiers casserait l'ensemble.
fn bundle(tree: &Tree, dir: u32, place: Place) -> Option<Kind> {
    if has_child(tree, dir, |_, n, c| n.is_dir() && tree.name(c) == b".git") {
        return Some(Kind::Project);
    }
    let software = |e: &str, n: &Node, _| !n.is_dir() && (e == "dll" || e == "exe" && place == Place::Other || e == "vdf" || e == "acf");
    has_child(tree, dir, software).then_some(Kind::Software)
}

fn examine(tree: &Tree, i: u32, place: Place, today: u16) -> Advice {
    let root = &tree.nodes[i as usize];
    let mut a = Advice {
        kind: match place {
            Place::Temp => Kind::Temp,
            Place::Downloads if !root.is_dir() && is(&tree.ext_name(root.ext), INSTALLERS) => Kind::Installer,
            Place::Downloads => Kind::Download,
            Place::App => Kind::AppData,
            Place::Synced => Kind::Synced,
            Place::Personal => Kind::Personal,
            _ => Kind::Other,
        },
        risk: Risk::Check,
        idle: (root.used_day != 0 && root.used_day <= today).then(|| today - root.used_day),
        sensitive: 0,
        example: None,
        cloud: 0,
        system: 0,
        unreadable: 0,
    };
    let (mut mine, mut files) = (0u32, 0u32);
    let mut stack = vec![i];
    while let Some(k) = stack.pop() {
        let n = &tree.nodes[k as usize];
        if n.is_dir() {
            a.unreadable += n.has(F_ERROR) as u32;
            if matches!(a.kind, Kind::Other | Kind::Personal | Kind::Download) {
                a.kind = bundle(tree, k, place).unwrap_or(a.kind);
            }
            stack.extend(tree.children(k));
            continue;
        }
        a.cloud += n.has(F_CLOUD) as u32;
        let ext = tree.ext_name(n.ext);
        files += 1;
        mine += is(&ext, MINE) as u32;
        if n.has(F_SYSTEM) {
            // Présents dans presque tous les dossiers, sans importance.
            a.system += !is(&tree.display_name(k).to_lowercase(), &["desktop.ini", "thumbs.db"]) as u32;
        }
        let look = place == Place::Secrets
            || is(&ext, SECRET_EXT)
            || !matches!(a.kind, Kind::Temp | Kind::Software) && is(&ext, DOCS);
        if n.has(F_PRIVATE) || look && (place == Place::Secrets || sensitive(&tree.display_name(k).to_lowercase(), &ext)) {
            a.sensitive += 1;
            a.example.get_or_insert(k);
        }
    }
    if a.kind == Kind::Other && mine * 2 >= files.max(1) {
        a.kind = Kind::Personal;
    }
    a.risk = if a.sensitive > 0 || a.system > 0 {
        Risk::High
    } else if matches!(a.kind, Kind::Temp | Kind::Installer) {
        Risk::Low
    } else {
        Risk::Check
    };
    a
}

/// Conseil pour un élément choisi à la main.
pub fn advise(tree: &Tree, i: u32) -> Advice {
    examine(tree, i, spot_of(tree, i).place, today())
}

/// L'âge fait l'essentiel de l'indice ; la nature de l'élément le corrige.
fn index(idle: u16, a: &Advice) -> u8 {
    const CURVE: [(f32, f32); 7] = [(0.0, 0.0), (90.0, 15.0), (180.0, 30.0), (365.0, 55.0), (730.0, 78.0), (1095.0, 88.0), (1825.0, 100.0)];
    let d = idle as f32;
    let base = CURVE.windows(2).find(|w| d <= w[1].0).map_or(100.0, |w| w[0].1 + (d - w[0].0) / (w[1].0 - w[0].0) * (w[1].1 - w[0].1));
    let shift = match a.kind {
        Kind::Temp => 20.0,
        Kind::Installer => 10.0,
        Kind::Download | Kind::Other => 0.0,
        Kind::Software | Kind::AppData | Kind::Project => -10.0,
        Kind::Personal | Kind::Synced => -15.0,
    } - if a.risk == Risk::High { 25.0 } else { 0.0 };
    (base + shift).clamp(1.0, 100.0) as u8
}

/// Éléments sans activité depuis `min_idle` jours et d'au moins `min_size` octets sur disque.
///
/// Un dossier entièrement délaissé forme une seule ligne ; sinon on descend dans son contenu.
pub fn suggest(tree: &Tree, min_idle: u16, min_size: u64) -> Vec<Suggestion> {
    let now = today();
    let mut out = vec![];
    let start = |r: u32| {
        let place = spot_of(tree, r).place;
        (r, place, bundle(tree, r, place).is_some())
    };
    let mut stack: Vec<_> = tree.roots().map(start).collect();
    while let Some((dir, place, whole)) = stack.pop() {
        if place == Place::Protected || whole {
            continue;
        }
        for c in tree.children(dir) {
            let n = &tree.nodes[c as usize];
            // Enfants triés par taille : la suite est encore plus petite.
            if n.alloc < min_size.max(1) {
                break;
            }
            let at = Spot { place, locked: false };
            let s = step(&at, &tree.display_name(c).to_lowercase(), n.is_dir(), n.has(F_SYSTEM | F_META), cfg!(windows));
            if s.place == Place::Protected || n.has(F_LINK | F_ERROR) {
                continue;
            }
            let idle = now.saturating_sub(n.used_day);
            let old = n.used_day != 0 && idle >= min_idle.max(1);
            // Dans les données d'une application, seul le dossier entier d'un logiciel délaissé a un sens.
            let piece = s.place == Place::App && place == Place::App;
            if old && !s.locked && !piece {
                let advice = examine(tree, c, s.place, now);
                if advice.unreadable == 0 {
                    out.push(Suggestion { node: c, index: index(idle, &advice), advice });
                }
            } else if n.is_dir() {
                stack.push((c, s.place, bundle(tree, c, s.place).is_some()));
            }
        }
    }
    out.sort_by_key(|s| (std::cmp::Reverse((s.index, tree.nodes[s.node as usize].alloc)), s.node));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn locked(p: &str) -> bool {
        locate(p, false, true).locked
    }

    #[test]
    fn windows_is_untouchable() {
        for p in [
            r"C:\", r"C:\Windows", r"c:\WINDOWS\System32\drivers\x.sys", r"C:\Program Files\App\a.txt", r"C:\Program Files (x86)", r"C:\ProgramData\x",
            r"C:\pagefile.sys", r"C:\hiberfil.sys", r"C:\$Recycle.Bin\x", r"C:\System Volume Information", r"C:\Users", r"C:\Users\Default\.rustup\x", r"C:\Users\Léa",
            r"C:\Users\Léa\AppData", r"C:\Users\Léa\AppData\Local", r"C:\Users\Léa\AppData\Local\Temp", r"C:\Users\Léa\Documents",
            r"C:\Users\Léa\Downloads", r"C:\Users\Léa\NTUSER.DAT", r"C:\Users\Léa\AppData\Roaming\Microsoft\Protect\k", r"\\?\C:\Windows\x",
            r"C:\Users\Léa\OneDrive - École", r"D:\Program Files\x", r"\\?\UNC\srv\part\Windows\x",
        ] {
            assert!(locked(p), "{p}");
        }
        for p in [
            r"C:\Users\Léa\Documents\vieux.docx", r"C:\Users\Léa\Downloads\setup.exe", r"C:\Users\Léa\AppData\Local\Temp\a.tmp",
            r"C:\Users\Léa\AppData\Roaming\VieuxJeu", r"D:\Films", r"D:\Films\Windows\x", r"C:\Temp\a",
        ] {
            assert!(!locked(p), "{p}");
        }
        assert!(locate("/usr/lib/x", false, false).locked && locate("/home/lea", false, false).locked);
        assert!(!locate("/home/lea/Documents/a", false, false).locked);
        // Analyse lancée depuis un dossier utilisateur
        assert_eq!(locate(r"C:\Users\Léa", true, true).place, Place::Profile);
        assert_eq!(locate(r"C:\Windows\Temp", true, true).place, Place::Protected);
    }

    #[test]
    fn sensitive_names() {
        for (n, e) in [("rib 2021.pdf", "pdf"), ("bulletin de paie.pdf", "pdf"), ("impôts_2020.pdf", "pdf"), ("a.kdbx", "kdbx"), ("relevé-mars.pdf", "pdf"), ("mot de passe.txt", "txt")] {
            assert!(sensitive(n, e), "{n}");
        }
        for n in ["tribune.pdf", "caribou.jpg", "film.mkv", "cvs.txt"] {
            assert!(!sensitive(n, "pdf"), "{n}");
        }
    }

    #[test]
    fn index_grows_with_age_and_caution() {
        let a = |kind, risk| Advice { kind, risk, idle: None, sensitive: 0, example: None, cloud: 0, system: 0, unreadable: 0 };
        let o = a(Kind::Other, Risk::Check);
        let v: Vec<u8> = [30, 90, 200, 365, 800, 2000, u16::MAX].iter().map(|&d| index(d, &o)).collect();
        assert!(v.windows(2).all(|w| w[0] <= w[1]) && v[6] == 100, "{v:?}");
        assert!(index(400, &a(Kind::Temp, Risk::Low)) > index(400, &o));
        assert!(index(400, &a(Kind::Personal, Risk::High)) < index(400, &a(Kind::Personal, Risk::Check)));
    }
}
