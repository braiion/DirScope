mod support;
use dirscope_core::tree::*;
use dirscope_core::treemap::{self, Weight};
use dirscope_core::{dupes, scan, scan_many, Engine, Progress, ScanOptions, Stage};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

struct Tmp(PathBuf);
impl Tmp {
    fn new(n: &str) -> Self {
        let p = std::env::temp_dir().join(format!("dirscope-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(p: &Path, engine: Engine) -> std::io::Result<Tree> {
    scan(p, &ScanOptions { engine, ..Default::default() }, &Progress::default()).map(|r| r.0)
}

/// Vérifie tous les invariants de l'arbre.
fn check(t: &Tree) {
    let mut seen = 1;
    let mut stack = vec![0u32];
    while let Some(i) = stack.pop() {
        let n = &t.nodes[i as usize];
        if !n.is_dir() {
            assert_eq!((n.files, n.child_count), (1, 0));
            continue;
        }
        let kids = &t.nodes[n.first_child as usize..(n.first_child + n.child_count) as usize];
        assert!(kids.iter().all(|k| k.parent == i && !k.has(F_DELETED)));
        assert!(kids.windows(2).all(|w| w[0].alloc >= w[1].alloc), "tri");
        assert_eq!(n.files, kids.iter().map(|k| k.files).sum::<u32>());
        assert_eq!(n.logical, kids.iter().map(|k| k.logical).sum::<u64>());
        assert!(n.alloc >= kids.iter().map(|k| k.alloc).sum::<u64>());
        seen += kids.len();
        stack.extend(t.children(i));
    }
    assert_eq!(seen, t.nodes.iter().filter(|n| !n.has(F_DELETED)).count());
}

fn find(t: &Tree, name: &str) -> u32 {
    (0..t.nodes.len() as u32).find(|&i| t.name(i) == name.as_bytes()).unwrap_or_else(|| panic!("{name} absent"))
}

fn sample(root: &Path) {
    for d in ["a", "a/b", "c", "vide"] {
        fs::create_dir(root.join(d)).unwrap();
    }
    fs::write(root.join("a/petit.txt"), [1u8; 100]).unwrap();
    fs::write(root.join("a/b/gros.BIN"), vec![2u8; 300_000]).unwrap();
    fs::write(root.join("c/copie.bin"), vec![2u8; 300_000]).unwrap();
    let mut other = vec![2u8; 300_000];
    other[150_000] = 3; // mêmes extrémités, milieu différent
    fs::write(root.join("c/presque.bin"), other).unwrap();
    fs::hard_link(root.join("c/copie.bin"), root.join("c/lien.bin")).unwrap();
}

#[test]
fn walk_totals_links_and_types() {
    let d = Tmp::new("walk");
    sample(&d.0);
    let t = run(&d.0, Engine::Walk).unwrap();
    check(&t);
    assert_eq!((t.nodes[0].files, t.nodes.len()), (5, 10));
    let links = ["copie.bin", "lien.bin"].map(|n| t.nodes[find(&t, n) as usize]);
    assert_eq!(links.iter().filter(|n| n.has(F_HARDLINK) && n.alloc == 0).count(), 1);
    assert_eq!(t.path(find(&t, "gros.BIN")), d.0.join("a").join("b").join("gros.BIN"));
    let ext = t.ext_stats();
    assert_eq!((t.ext_name(ext[0].ext).as_ref(), ext[0].files), ("bin", 4));
    assert_eq!(t.search("GROS", 10), vec![find(&t, "gros.BIN")]);
    let top = t.top_files(2);
    assert!(top.len() == 2 && t.nodes[top[0] as usize].alloc >= 300_000);
    assert!(t.top_files(0).is_empty());
}

#[test]
fn duplicates_are_exact() {
    let d = Tmp::new("dupes");
    sample(&d.0);
    let t = run(&d.0, Engine::Walk).unwrap();
    let g = dupes::find(&t, 0, 1, 2, &Progress::default()).unwrap();
    assert_eq!(g.len(), 1);
    assert_eq!((g[0].files.len(), g[0].wasted()), (2, 300_000));
    assert!(!g[0].files.contains(&find(&t, "presque.bin")));
}

#[test]
fn missing_root_is_an_error() {
    let d = Tmp::new("missing");
    assert!(run(&d.0.join("absent"), Engine::Auto).is_err());
    fs::write(d.0.join("f"), "x").unwrap();
    assert!(run(&d.0.join("f"), Engine::Auto).is_err());
}

#[test]
fn mft_layouts() {
    let d = Tmp::new("mft");
    for (files, fragments, overflow) in [(1, 1, false), (20_000, 1, false), (20_000, 7, false), (20_000, 7, true)] {
        let p = d.0.join("v.img");
        let e = support::write(&p, &support::Image { files, per_dir: 12, fragments, overflow }).unwrap();
        for threads in [1, 4] {
            let o = ScanOptions { engine: Engine::Mft, threads, ..Default::default() };
            let (t, r) = scan(&p, &o, &Progress::default()).unwrap();
            check(&t);
            assert_eq!((r.engine, r.unreachable), (Engine::Mft, 0));
            let n = t.nodes[0];
            let got = support::Expected { files: n.files, dirs: (t.nodes.len() as u32) - 1 - n.files, logical: n.logical, alloc: n.alloc };
            assert_eq!(got, e, "{files} {fragments} {overflow}");
            assert_eq!(n.mtime, 1_700_000_000);
        }
    }
}

#[test]
fn damaged_images_fail_cleanly() {
    let d = Tmp::new("bad");
    let p = d.0.join("v.img");
    support::write(&p, &support::Image { files: 300, per_dir: 12, fragments: 2, overflow: true }).unwrap();
    let good = fs::read(&p).unwrap();
    let q = d.0.join("w.img");
    fs::write(&q, &good[..good.len() / 2]).unwrap();
    let _ = run(&q, Engine::Mft);
    fs::write(&q, vec![0; 8192]).unwrap();
    assert!(run(&q, Engine::Mft).is_err());
    // Octets corrompus au hasard : erreur ou arbre cohérent, jamais de panique ni de boucle.
    let mut x = 42u64;
    for _ in 0..300 {
        let mut b = good.clone();
        for _ in 0..40 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let i = (x >> 33) as usize % b.len();
            // Épargne les gardes de fin de secteur pour atteindre le décodage.
            if i % 512 < 510 {
                b[i] = (x >> 20) as u8;
            }
        }
        fs::write(&q, &b).unwrap();
        if let Ok(t) = run(&q, Engine::Mft) {
            check(&t);
        }
    }
}

#[test]
fn removal_keeps_tree_consistent() {
    let d = Tmp::new("rm");
    let p = d.0.join("v.img");
    support::write(&p, &support::Image { files: 3000, per_dir: 12, fragments: 1, overflow: false }).unwrap();
    let mut t = run(&p, Engine::Mft).unwrap();
    let mut x = 7u64;
    for _ in 0..200 {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let i = (x >> 33) as u32 % t.nodes.len() as u32;
        if i == 0 || t.nodes[i as usize].has(F_DELETED) {
            continue;
        }
        // Un témoin vivant doit rester retrouvable après les déplacements.
        let witness = t.top_files(1)[0];
        let name = t.name(witness).to_vec();
        let gone = t.is_ancestor(i, witness);
        let before = t.nodes[0].alloc;
        let size = t.nodes[i as usize].alloc;
        let moves = t.remove(i);
        check(&t);
        assert_eq!(t.nodes[0].alloc, before - size);
        if !gone {
            let w = moves.iter().fold(witness, |w, m| m.apply(w));
            assert_eq!(t.name(w), name);
        }
    }
}

#[test]
fn treemap_is_proportional() {
    let d = Tmp::new("map");
    let p = d.0.join("v.img");
    support::write(&p, &support::Image { files: 2000, per_dir: 12, fragments: 1, overflow: false }).unwrap();
    let t = run(&p, Engine::Mft).unwrap();
    for w in [Weight::Alloc, Weight::Logical] {
        let l = treemap::layout(&t, 0, 1000, 700, w);
        let area: f64 = l.tiles.iter().map(|t| t.rect.w() as f64 * t.rect.h() as f64).sum();
        assert!((area / 700_000.0 - 1.0).abs() < 0.01, "aire {area}");
        let total = w.of(&t.nodes[0]) as f64;
        for tile in l.tiles.iter().filter(|x| x.rect.w() > 5.0 && x.rect.h() > 5.0) {
            let want = w.of(&t.nodes[tile.node as usize]) as f64 / total;
            let got = tile.rect.w() as f64 * tile.rect.h() as f64 / 700_000.0;
            assert!((got / want - 1.0).abs() < 0.02, "{got} {want}");
        }
        let c = &l.tiles[0];
        assert_eq!(l.hit(c.rect.x0 + 0.5, c.rect.y0 + 0.5), Some(c.node));
        assert_eq!(l.render([0; 3], |_| [200; 3]).len(), 1000 * 700 * 4);
    }
    assert!(treemap::layout(&t, 0, 0, 10, Weight::Alloc).tiles.is_empty());
}

#[test]
fn suggestions_group_and_warn() {
    use dirscope_core::advice::{self, Kind, Risk};
    use std::time::{Duration, SystemTime};
    // Arborescence hors du dossier temporaire du système : ce lieu influence le classement.
    let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("conseil-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let d = Tmp(base);
    let old = SystemTime::now() - Duration::from_secs(800 * 86_400);
    let put = |p: &str, aged: bool| {
        let f = d.0.join(p);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, vec![1u8; 50_000]).unwrap();
        if aged {
            let t = fs::FileTimes::new().set_accessed(old).set_modified(old);
            #[cfg(windows)]
            let t = std::os::windows::fs::FileTimesExt::set_created(t, old);
            fs::File::options().write(true).open(&f).unwrap().set_times(t).unwrap();
        }
    };
    for p in ["vieux/a.bin", "vieux/sous/b.bin", "mixte/ancien.bin", "actif/jeu.dll", "actif/ancien.pak", "papiers/passeport.pdf"] {
        put(p, true);
    }
    put("mixte/neuf.bin", false);
    put("actif/save.bin", false);
    let mut t = run(&d.0, Engine::Walk).unwrap();
    // Sous Linux, la date de création ne se modifie pas : on la neutralise dans l'arbre.
    let days = (old.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() / 86_400) as u16;
    for n in ["a.bin", "b.bin", "ancien.bin", "jeu.dll", "ancien.pak", "passeport.pdf", "vieux", "sous", "papiers"] {
        let i = find(&t, n) as usize;
        if cfg!(windows) {
            assert_eq!(t.nodes[i].used_day, days, "{n}");
        }
        t.nodes[i].used_day = days;
    }
    let s = advice::suggest(&t, 365, 1);
    let mut names: Vec<_> = s.iter().map(|s| t.display_name(s.node).into_owned()).collect();
    names.sort();
    // « actif » contient un logiciel encore utilisé : rien n'en est proposé, pas même son vieux fichier.
    assert_eq!(names, ["ancien.bin", "papiers", "vieux"]);
    let papers = s.iter().find(|s| t.name(s.node) == b"papiers").unwrap();
    assert_eq!((papers.advice.risk, papers.advice.sensitive), (Risk::High, 1));
    assert_eq!(papers.node, s.last().unwrap().node);
    // Des documents restent personnels, même rangés n'importe où.
    assert_eq!(papers.advice.kind, Kind::Personal);
    assert_eq!(advice::advise(&t, find(&t, "actif")).kind, Kind::Software);
    assert!(advice::suggest(&t, 900, 1).is_empty());
}

#[cfg(windows)]
#[test]
fn real_windows_paths_are_guarded() {
    use dirscope_core::{advice::check_deletable, sys::move_to_trash};
    for p in [r"C:\Windows\notepad.exe", r"C:\Windows\System32", r"C:\Program Files\Common Files", r"C:\Users\Public", r"C:\PROGRA~1\Common Files", r"C:\Users\..\Windows\win.ini"] {
        assert!(check_deletable(Path::new(p)).is_err(), "{p}");
    }
    let d = Tmp(Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("corbeille-{}", std::process::id())));
    fs::create_dir_all(&d.0).unwrap();
    let f = d.0.join("à jeter.txt");
    fs::write(&f, "x").unwrap();
    check_deletable(&f).unwrap();
    move_to_trash(&f).unwrap();
    assert!(!f.exists());
}

#[test]
fn several_places_at_once() {
    let d = Tmp::new("plusieurs");
    let paths: Vec<PathBuf> = ["un", "deux", "absent"].iter().map(|n| d.0.join(n)).collect();
    for p in &paths[..2] {
        fs::create_dir(p).unwrap();
        sample(p);
    }
    fs::write(paths[1].join("plus.zip"), vec![7u8; 400_000]).unwrap();
    let progress: Vec<Progress> = paths.iter().map(|_| Progress::default()).collect();
    let opts = ScanOptions { engine: Engine::Walk, ..Default::default() };
    let (mut t, scans) = scan_many(&paths, &opts, &progress).unwrap();
    check(&t);
    assert_eq!(scans.iter().map(|s| s.1.is_ok()).collect::<Vec<_>>(), [true, true, false]);
    assert_eq!(progress[2].stage(), Stage::Failed);
    for p in &progress[..2] {
        // La somme des parts de dossiers retombe exactement sur le total.
        let (n, total) = (p.done.load(Relaxed), p.total.load(Relaxed));
        assert!(n == total && total > 0 && p.fraction() == 1.0);
    }
    assert!(t.is_combined());
    assert_eq!((t.roots(), t.nodes[0].files, t.dir_count()), (1..3, 11, 8));
    // Le plus gros d'abord, chemins et extensions intacts après la réunion.
    assert_eq!(t.path(1), paths[1]);
    let zip = find(&t, "plus.zip");
    assert_eq!((t.path(zip), &*t.ext_name(t.nodes[zip as usize].ext)), (paths[1].join("plus.zip"), "zip"));
    for i in 1..t.nodes.len() as u32 {
        assert!(t.path(i).exists());
    }
    // Le même fichier présent dans les deux emplacements est un doublon.
    let g = dupes::find(&t, 0, 100_000, 0, &Progress::default()).unwrap();
    assert!(g[0].files.iter().map(|&f| t.path(f)).filter(|p| p.starts_with(&paths[0])).count() > 0);
    assert!(g[0].files.iter().map(|&f| t.path(f)).filter(|p| p.starts_with(&paths[1])).count() > 0);
    assert!(dirscope_core::advice::is_protected(&t, 0) && dirscope_core::advice::is_protected(&t, 2));
    let mut csv = vec![];
    dirscope_core::export::csv(&t, &mut csv).unwrap();
    assert_eq!(String::from_utf8(csv).unwrap().lines().count(), t.nodes.len());
    t.remove(zip);
    check(&t);

    let two = [Progress::default(), Progress::default()];
    let e = scan_many(&[paths[0].clone(), paths[0].join("a")], &opts, &two).err().unwrap();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput);
}

#[test]
fn destroy_never_follows_links() {
    use dirscope_core::sys::destroy;
    let d = Tmp::new("detruire");
    let (keep, gone) = (d.0.join("garder"), d.0.join("jeter"));
    fs::create_dir_all(gone.join("sous")).unwrap();
    fs::create_dir(&keep).unwrap();
    fs::write(keep.join("précieux.txt"), "x").unwrap();
    // Fichier en lecture seule : supprimé quand même, l'utilisateur l'a demandé.
    let ro = gone.join("sous/lecture seule.txt");
    fs::write(&ro, "x").unwrap();
    let mut perm = fs::metadata(&ro).unwrap().permissions();
    perm.set_readonly(true);
    fs::set_permissions(&ro, perm.clone()).unwrap();
    let alone = d.0.join("seul.txt");
    fs::write(&alone, "x").unwrap();
    fs::set_permissions(&alone, perm).unwrap();
    let link = |at: &Path| {
        #[cfg(unix)]
        std::os::unix::fs::symlink(&keep, at).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(at).arg(&keep).output().unwrap().status.success());
    };
    let direct = d.0.join("lien");
    link(&direct);
    link(&gone.join("lien"));
    for p in [&gone, &direct, &alone] {
        destroy(p).unwrap();
        assert!(fs::symlink_metadata(p).is_err());
    }
    assert!(keep.join("précieux.txt").exists());
    assert!(destroy(&gone).is_err());
}
