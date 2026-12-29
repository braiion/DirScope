mod mcp;

use dirscope_core::export::human;
use dirscope_core::lang::{self, tr};
use dirscope_core::{advice, dupes, export, scan_many, tf, Engine, Progress, ScanOptions, Stage};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

const HELP_FR: &str = "\
Usage : dirscope-cli <chemin>... [options]

        dirscope-cli mcp   connecteur pour assistant IA (lecture seule)

Plusieurs disques ou dossiers sont analysés en même temps et réunis.

  --engine auto|mft|walk  moteur (mft : volume NTFS en administrateur, ou image disque)
  --threads N             nombre de threads
  --top N                 éléments affichés par liste (20 par défaut)
  --types                 statistiques par extension
  --files                 plus gros fichiers
  --search TEXTE          recherche par nom
  --dupes [TAILLE_MIN]    doublons (taille minimale en octets, 1 Mio par défaut)
  --unused [JOURS]        éléments délaissés, avec indice et avertissements (365 jours par défaut)
  --lang fr|en            langue (celle du système par défaut)
  --csv FICHIER           export complet
  --cross-device          traverser les points de montage (Unix)

Code de sortie : 0 complet, 2 si des dossiers n'ont pas pu être lus, 1 en cas d'échec.";

const HELP_EN: &str = "\
Usage: dirscope-cli <path>... [options]
       dirscope-cli mcp   connector for AI assistants (read-only)

Several drives or folders are scanned at the same time and combined.

  --engine auto|mft|walk  engine (mft: NTFS volume as administrator, or disk image)
  --threads N             number of threads
  --top N                 items shown per list (20 by default)
  --types                 statistics by extension
  --files                 largest files
  --search TEXT           search by name
  --dupes [MIN_SIZE]      duplicates (minimum size in bytes, 1 MiB by default)
  --unused [DAYS]         unused items, with index and warnings (365 days by default)
  --lang fr|en            language (system language by default)
  --csv FILE              full export
  --cross-device          cross mount points (Unix)

Exit code: 0 complete, 2 if some folders could not be read, 1 on failure.";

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
        let mut val = || it.next().ok_or(tf!("{s} attend une valeur", "{s} needs a value"));
        let int = |v: std::ffi::OsString| v.to_string_lossy().parse::<usize>().map_err(|_| tf!("nombre invalide pour {s}", "invalid number for {s}"));
        match s.as_str() {
            "-h" | "--help" => return Ok(None),
            "--engine" => {
                a.opts.engine = match val()?.to_str() {
                    Some("auto") => Engine::Auto,
                    Some("mft") => Engine::Mft,
                    Some("walk") => Engine::Walk,
                    _ => return Err(tr("moteur inconnu : auto, mft ou walk", "unknown engine: auto, mft or walk").into()),
                }
            }
            "--threads" => a.opts.threads = int(val()?)?,
            "--top" => a.top = int(val()?)?,
            "--lang" => match val()?.to_str() {
                Some("fr") => lang::set_english(false),
                Some("en") => lang::set_english(true),
                _ => return Err(tr("langue inconnue : fr ou en", "unknown language: fr or en").into()),
            },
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
            _ if s.starts_with("--") => return Err(tf!("option inconnue : {s}", "unknown option: {s}")),
            _ => a.paths.push(arg.into()),
        }
    }
    if a.paths.is_empty() {
        return Err(tr("chemin manquant", "missing path").into());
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
                        tf!("{} {about}{:.0} % ({items} éléments)", "{} {about}{:.0}% ({items} items)", d.display(), p.fraction() * 100.0)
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
    writeln!(out, "{}", tf!("{} : {} sur disque, {} logiques, {} fichiers, {} dossiers", "{}: {} on disk, {} logical, {} files, {} folders",
        tree.display_path(0),
        human(r.alloc),
        human(r.logical),
        r.files,
        tree.dir_count()))?;
    let mut errors = 0;
    for (path, rep) in &scans {
        let name = if scans.len() > 1 { format!("{} : ", path.display()) } else { String::new() };
        let rep = match rep {
            Ok(r) => r,
            Err(e) => {
                eprintln!("{}", tf!("{name}analyse impossible : {e}", "{name}scan failed: {e}"));
                errors += 1;
                continue;
            }
        };
        if let Some(why) = &rep.fallback {
            eprintln!("{}", tf!("{name}lecture MFT impossible ({why}), parcours des dossiers.", "{name}cannot read the MFT ({why}), walking folders."));
        }
        let (read, build) = (rep.read_time.as_secs_f64(), rep.build_time.as_secs_f64());
        writeln!(out, "{}", tf!("{name}moteur {:?}, {:.3} s (lecture {read:.3} s, assemblage {build:.3} s)", "{name}engine {:?}, {:.3} s (read {read:.3} s, build {build:.3} s)", rep.engine, read + build))?;
        if rep.errors > 0 {
            writeln!(out, "{}", tf!("{name}analyse incomplète, {} dossiers illisibles", "{name}incomplete scan, {} unreadable folders", rep.errors))?;
        }
        errors += rep.errors;
    }
    writeln!(out, "{}", tf!("Durée totale {:.3} s, {} en mémoire", "Total time {:.3} s, {} in memory", wall.as_secs_f64(), human((tree.nodes.len() * 48 + tree.names.len()) as u64)))?;
    let line = |out: &mut dyn Write, i: u32| {
        let n = &tree.nodes[i as usize];
        writeln!(out, "{:>12}  {}", human(n.alloc), tree.display_path(i))
    };
    writeln!(out, "{}", tf!("\nContenu de la racine :", "\nTop level:"))?;
    for i in tree.children(0).take(a.top) {
        line(&mut out, i)?;
    }
    if a.types {
        writeln!(out, "{}", tf!("\nTypes de fichiers :", "\nFile types:"))?;
        for s in tree.ext_stats().iter().take(a.top) {
            let e = tree.ext_name(s.ext);
            writeln!(out, "{}", tf!("{:>12}  {:>9} fichiers  {}", "{:>12}  {:>9} files  {}", human(s.alloc), s.files, if e.is_empty() { tr("(sans)", "(none)").into() } else { e }))?;
        }
    }
    if a.files {
        writeln!(out, "{}", tf!("\nPlus gros fichiers :", "\nLargest files:"))?;
        for i in tree.top_files(a.top) {
            line(&mut out, i)?;
        }
    }
    if let Some(q) = &a.search {
        writeln!(out, "{}", tf!("\nRecherche « {q} » :", "\nSearch “{q}”:"))?;
        for i in tree.search(q, a.top) {
            line(&mut out, i)?;
        }
    }
    if let Some(min) = a.dupes {
        out.flush()?;
        let groups = dupes::find(&tree, 0, min, 0, &Progress::default())?;
        let waste: u64 = groups.iter().map(|g| g.wasted()).sum();
        writeln!(out, "{}", tf!("\n{} groupes de doublons, {} récupérables :", "\n{} groups of duplicates, {} recoverable:", groups.len(), human(waste)))?;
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
        writeln!(out, "{}", tf!("\n{} éléments sans activité depuis {days} jours, {} :", "\n{} items without activity for {days} days, {}:", list.len(), human(sum)))?;
        if dirscope_core::sys::tracks_access() == Some(false) {
            writeln!(out, "{}", tf!("(ce système n'enregistre pas l'ouverture des fichiers : seules création et modification comptent)", "(this system does not record file openings: only creation and modification count)"))?;
        }
        for s in list.iter().take(a.top) {
            let risk = tr(["peu risqué", "à vérifier", "SENSIBLE"], ["low risk", "check first", "SENSITIVE"])[s.advice.risk as usize];
            let size = human(tree.nodes[s.node as usize].alloc);
            writeln!(out, "{:>3}/100 {size:>12}  {risk:<10}  {:<23}  {}", s.index, s.advice.kind.label(), tree.display_path(s.node))?;
        }
    }
    if let Some(p) = &a.csv {
        let mut f = io::BufWriter::new(std::fs::File::create(p)?);
        export::csv(&tree, &mut f)?;
        f.flush()?;
        writeln!(out, "{}", tf!("\nExport écrit dans {}", "\nExport written to {}", p.display()))?;
    }
    out.flush()?;
    Ok(if errors > 0 { ExitCode::from(2) } else { ExitCode::SUCCESS })
}

fn main() -> ExitCode {
    lang::set_english(!dirscope_core::sys::speaks_french());
    if std::env::args_os().nth(1).is_some_and(|a| a == "mcp") {
        lang::set_english(true);
        return mcp::serve().map_or(ExitCode::FAILURE, |_| ExitCode::SUCCESS);
    }
    match parse() {
        Ok(None) => {
            println!("{}", tr(HELP_FR, HELP_EN));
            ExitCode::SUCCESS
        }
        Ok(Some(a)) => run(a).unwrap_or_else(|e| {
            eprintln!("{}", tf!("Erreur : {e}", "Error: {e}"));
            ExitCode::FAILURE
        }),
        Err(e) => {
            eprintln!("{e}\n\n{}", tr(HELP_FR, HELP_EN));
            ExitCode::FAILURE
        }
    }
}
