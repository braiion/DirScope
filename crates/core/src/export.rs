//! Export CSV et format lisible des tailles.
use crate::tree::*;
use std::io::{self, Write};

pub fn human(n: u64) -> String {
    const U: [&str; 6] = ["o", "Kio", "Mio", "Gio", "Tio", "Pio"];
    let (mut v, mut i) = (n as f64, 0);
    // Seuil à 1023,95 pour ne jamais afficher « 1024,0 ».
    while v >= if i == 0 { 1024.0 } else { 1023.95 } && i + 1 < U.len() {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} o")
    } else {
        format!("{v:.1} {}", U[i]).replace('.', ",")
    }
}

fn quoted(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Tout l'arbre, un élément par ligne.
pub fn csv(tree: &Tree, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "chemin,type,taille_disque,taille_logique,fichiers,modifie_unix,lien_physique,derniere_activite_jour")?;
    let mut stack: Vec<u32> = tree.roots().rev().collect();
    while let Some(i) = stack.pop() {
        let n = &tree.nodes[i as usize];
        writeln!(
            out,
            "{},{},{},{},{},{},{},{}",
            quoted(&tree.display_path(i)),
            if n.is_dir() { "dossier" } else { "fichier" },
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
