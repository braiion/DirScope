use dirscope_core::export::human;
use dirscope_core::{advice, dupes, export, scan_many, Engine, Progress, ScanOptions, Stage};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

const HELP: &str = "\
Usage : dirscope-cli <chemin>... [options]

Plusieurs disques ou dossiers sont analysés en même temps et réunis.

  --engine auto|mft|walk  moteur (mft : volume NTFS en administrateur, ou image disque)
  --threads N             nombre de threads
  --top N                 éléments affichés par liste (20 par défaut)
  --types                 statistiques par extension
  --files                 plus gros fichiers
  --search TEXTE          recherche par nom
  --dupes [TAILLE_MIN]    doublons (taille minimale en octets, 1 Mio par défaut)
  --unused [JOURS]        éléments délaissés, avec indice et avertissements (365 jours par défaut)
  --csv FICHIER           export complet
  --cross-device          traverser les points de montage (Unix)

Code de sortie : 0 complet, 2 si des dossiers n'ont pas pu être lus, 1 en cas d'échec.";

struct Args {
    paths: Vec<PathBuf>,
    opts: ScanOptions,
    top: usize,
    types: bool,
    files: bool,
    search: Option<String>,
    dupes: Option<u64>,
    unused: Option<u16>,
    csv: Option<PathBuf>,
}

fn parse() -> Result<Option<Args>, String> {
    let mut a = Args { paths: vec![], opts: ScanOptions::default(), top: 20, types: false, files: false, search: None, dupes: None, unused: None, csv: None };
    let mut it = std::env::args_os().skip(1).peekable();
    while let Some(arg) = it.next() {
        let s = arg.to_string_lossy().into_owned();
        let mut val = || it.next().ok_or(format!("{s} attend une valeur"));
        let int = |v: std::ffi::OsString| v.to_string_lossy().parse::<usize>().map_err(|_| format!("nombre invalide pour {s}"));
        match s.as_str() {
            "-h" | "--help" => return Ok(None),
            "--engine" => {
                a.opts.engine = match val()?.to_str() {
                    Some("auto") => Engine::Auto,
                    Some("mft") => Engine::Mft,
                    Some("walk") => Engine::Walk,
                    _ => return Err("moteur inconnu : auto, mft ou walk".into()),
                }
            }
            "--threads" => a.opts.threads = int(val()?)?,
            "--top" => a.top = int(val()?)?,
            "--types" => a.types = true,
            "--files" => a.files = true,
            "--cross-device" => a.opts.cross_device = true,
            "--search" => a.search = Some(val()?.to_string_lossy().into_owned()),
            "--csv" => a.csv = Some(val()?.into()),
            "--dupes" => {
                let n = it.peek().and_then(|v| v.to_str()?.parse().ok());
                if n.is_some() {
                    it.next();
                }
                a.dupes = Some(n.unwrap_or(1 << 20));
            }
            "--unused" => {
                let n = it.peek().and_then(|v| v.to_str()?.parse().ok());
                if n.is_some() {
                    it.next();
                }
                a.unused = Some(n.unwrap_or(365));
            }
            _ if s.starts_with("--") => return Err(format!("option inconnue : {s}")),
            _ => a.paths.push(arg.into()),
        }
    }
    if a.paths.is_empty() {
        return Err("chemin manquant".into());
    }
    Ok(Some(a))
}

fn run(a: Args) -> io::Result<ExitCode> {
    let progress: Vec<Progress> = a.paths.iter().map(|_| Progress::default()).collect();
    let clock = Instant::now();
    let over = AtomicBool::new(false);
    let result = std::thread::scope(|s| {
        let ticker = s.spawn(|| {
            // Silencieux pour les analyses courtes, puis une ligne toutes les 5 s sur la sortie d'erreur.
            let start = Instant::now();
            loop {
                std::thread::park_timeout(Duration::from_secs(5));
                if over.load(Relaxed) {
                    return;
                }
                let each: Vec<String> = (a.paths.iter().zip(&progress))
                    .map(|(d, p)| {
                        let about = if p.stage() == Stage::Folders { "≈ " } else { "" };
                        let items = p.files.load(Relaxed) + p.dirs.load(Relaxed);
                        format!("{} {about}{:.0} % ({items} éléments)", d.display(), p.fraction() * 100.0)
                    })
                    .collect();
                eprintln!("{:>4} s : {}", start.elapsed().as_secs(), each.join(", "));
            }
        });
        let r = scan_many(&a.paths, &a.opts, &progress);
        over.store(true, Relaxed);
        ticker.thread().unpark();
        r
    });
    let (tree, scans) = result?;
    let wall = clock.elapsed();
    let mut out = io::BufWriter::new(io::stdout().lock());
    let r = &tree.nodes[0];
    writeln!(
        out,
        "{} : {} sur disque, {} logiques, {} fichiers, {} dossiers",
        tree.display_path(0),
        human(r.alloc),
        human(r.logical),
        r.files,
        tree.dir_count()
    )?;
    let mut errors = 0;
    for (path, rep) in &scans {
        let name = if scans.len() > 1 { format!("{} : ", path.display()) } else { String::new() };
        let rep = match rep {
            Ok(r) => r,
            Err(e) => {
                eprintln!("{name}analyse impossible : {e}");
                errors += 1;
                continue;
            }
        };
        if let Some(why) = &rep.fallback {
            eprintln!("{name}lecture MFT impossible ({why}), parcours des dossiers.");
        }
        let (read, build) = (rep.read_time.as_secs_f64(), rep.build_time.as_secs_f64());
        writeln!(out, "{name}moteur {:?}, {:.3} s (lecture {read:.3} s, assemblage {build:.3} s)", rep.engine, read + build)?;
        if rep.errors > 0 {
            writeln!(out, "{name}analyse incomplète, {} dossiers illisibles", rep.errors)?;
        }
        errors += rep.errors;
    }
    writeln!(out, "Durée totale {:.3} s, {} en mémoire", wall.as_secs_f64(), human((tree.nodes.len() * 48 + tree.names.len()) as u64))?;
    let line = |out: &mut dyn Write, i: u32| {
        let n = &tree.nodes[i as usize];
        writeln!(out, "{:>12}  {}", human(n.alloc), tree.display_path(i))
    };
    writeln!(out, "\nContenu de la racine :")?;
    for i in tree.children(0).take(a.top) {
        line(&mut out, i)?;
    }
    if a.types {
        writeln!(out, "\nTypes de fichiers :")?;
        for s in tree.ext_stats().iter().take(a.top) {
            let e = tree.ext_name(s.ext);
            writeln!(out, "{:>12}  {:>9} fichiers  {}", human(s.alloc), s.files, if e.is_empty() { "(sans)".into() } else { e })?;
        }
    }
    if a.files {
        writeln!(out, "\nPlus gros fichiers :")?;
        for i in tree.top_files(a.top) {
            line(&mut out, i)?;
        }
    }
    if let Some(q) = &a.search {
        writeln!(out, "\nRecherche « {q} » :")?;
        for i in tree.search(q, a.top) {
            line(&mut out, i)?;
        }
    }
    if let Some(min) = a.dupes {
        out.flush()?;
        let groups = dupes::find(&tree, 0, min, 0, &Progress::default())?;
        let waste: u64 = groups.iter().map(|g| g.wasted()).sum();
        writeln!(out, "\n{} groupes de doublons, {} récupérables :", groups.len(), human(waste))?;
        for g in groups.iter().take(a.top) {
            writeln!(out, "{} × {}", g.files.len(), human(g.size))?;
            for &i in &g.files {
                writeln!(out, "    {}", tree.display_path(i))?;
            }
        }
    }
    if let Some(days) = a.unused {
        let list = advice::suggest(&tree, days, 1 << 20);
        let sum: u64 = list.iter().map(|s| tree.nodes[s.node as usize].alloc).sum();
        writeln!(out, "\n{} éléments sans activité depuis {days} jours, {} :", list.len(), human(sum))?;
        if dirscope_core::sys::tracks_access() == Some(false) {
            writeln!(out, "(ce système n'enregistre pas l'ouverture des fichiers : seules création et modification comptent)")?;
        }
        for s in list.iter().take(a.top) {
            let risk = ["peu risqué", "à vérifier", "SENSIBLE"][s.advice.risk as usize];
            let size = human(tree.nodes[s.node as usize].alloc);
            writeln!(out, "{:>3}/100 {size:>12}  {risk:<10}  {:<23}  {}", s.index, s.advice.kind.label(), tree.display_path(s.node))?;
        }
    }
    if let Some(p) = &a.csv {
        let mut f = io::BufWriter::new(std::fs::File::create(p)?);
        export::csv(&tree, &mut f)?;
        f.flush()?;
        writeln!(out, "\nExport écrit dans {}", p.display())?;
    }
    out.flush()?;
    Ok(if errors > 0 { ExitCode::from(2) } else { ExitCode::SUCCESS })
}

fn main() -> ExitCode {
    match parse() {
        Ok(None) => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(Some(a)) => run(a).unwrap_or_else(|e| {
            eprintln!("Erreur : {e}");
            ExitCode::FAILURE
        }),
        Err(e) => {
            eprintln!("{e}\n\n{HELP}");
            ExitCode::FAILURE
        }
    }
}
