//! Export CSV et format lisible des tailles.
use crate::lang::{english, tr};
use crate::tree::*;
use std::io::{self, Write};

pub fn human(n: u64) -> String {
    let u = tr(["o", "Kio", "Mio", "Gio", "Tio", "Pio"], ["B", "KiB", "MiB", "GiB", "TiB", "PiB"]);
    let (mut v, mut i) = (n as f64, 0);
    // Seuil à 1023,95 pour ne jamais afficher « 1024,0 ».
    while v >= if i == 0 { 1024.0 } else { 1023.95 } && i + 1 < u.len() {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} {}", u[0])
    } else {
        decimal(format!("{v:.1} {}", u[i]))
    }
}

/// Virgule décimale en français.
pub fn decimal(s: String) -> String {
    if english() {
        s
    } else {
        s.replace('.', ",")
    }
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Tout l'arbre, un élément par ligne. En-têtes identiques dans les deux langues, pour les tableurs et les scripts.
pub fn csv(tree: &Tree, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "path,type,size_on_disk,size,files,modified_unix,hard_link,last_activity_day")?;
    let mut stack: Vec<u32> = tree.roots().rev().collect();
    while let Some(i) = stack.pop() {
        let n = &tree.nodes[i as usize];
        writeln!(
            out,
            "{},{},{},{},{},{},{},{}",
            quoted(&tree.display_path(i)),
            if n.is_dir() { "folder" } else { "file" },
            n.alloc,
            n.logical,
            n.files,
            n.mtime,
            n.has(F_HARDLINK) as u8,
            n.used_day
        )?;
        stack.extend(tree.children(i).rev());
    }
    Ok(())
}
