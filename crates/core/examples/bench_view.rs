//! bench_view <image ou dossier> : temps des opérations d'affichage.
use dirscope_core::{scan, treemap, Engine, Progress, ScanOptions};
use std::time::Instant;

fn time<T>(what: &str, mut f: impl FnMut() -> T) -> T {
    let mut best = f64::MAX;
    let mut out = None;
    for _ in 0..5 {
        let t = Instant::now();
        out = Some(f());
        best = best.min(t.elapsed().as_secs_f64());
    }
    println!("{what:<28} {:>8.2} ms", best * 1000.0);
    out.unwrap()
}

fn main() -> std::io::Result<()> {
    let p = std::path::PathBuf::from(std::env::args_os().nth(1).expect("chemin"));
    let engine = if p.is_dir() { Engine::Auto } else { Engine::Mft };
    let (tree, _) = scan(&p, &ScanOptions { engine, ..Default::default() }, &Progress::default())?;
    println!("{} éléments", tree.nodes.len());
    let l = time("mise en page 1920×1080", || treemap::layout(&tree, 0, 1920, 1080, treemap::Weight::Alloc));
    println!("{} tuiles", l.tiles.len());
    time("rendu 1920×1080", || l.render([32; 3], |_| [200, 100, 50]));
    time("types de fichiers", || tree.ext_stats());
    time("1000 plus gros fichiers", || tree.top_files(1000));
    time("recherche par nom", || tree.search("numero 1999", 1000));
    Ok(())
}
