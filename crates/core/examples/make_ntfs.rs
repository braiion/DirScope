//! make_ntfs <sortie> <fichiers> [fragments] : image NTFS synthétique pour les mesures.
#[path = "../tests/support/mod.rs"]
mod support;

fn main() -> std::io::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let files = a[2].parse().expect("nombre de fichiers");
    let fragments = a.get(3).map_or(1, |v| v.parse().expect("fragments"));
    let e = support::write(a[1].as_ref(), &support::Image { files, per_dir: 12, fragments, overflow: false })?;
    println!("{e:?}");
    Ok(())
}
