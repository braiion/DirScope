//! Noms stockés en WTF-8 : sans perte pour les noms Windows invalides en UTF-16, compacts pour les autres.
use std::collections::HashMap;

/// Ajoute des unités UTF-16 à `out` en WTF-8 et renvoie le nombre d'octets écrits.
pub fn push_wtf8(units: impl Iterator<Item = u16>, out: &mut Vec<u8>) -> usize {
    let start = out.len();
    for c in char::decode_utf16(units) {
        match c {
            Ok(c) if c.is_ascii() => out.push(c as u8),
            Ok(c) => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            Err(e) => {
                let u = e.unpaired_surrogate();
                out.extend_from_slice(&[0xE0 | (u >> 12) as u8, 0x80 | ((u >> 6) & 0x3F) as u8, 0x80 | (u & 0x3F) as u8]);
            }
        }
    }
    out.len() - start
}

/// Inverse de [`push_wtf8`].
pub fn wtf8_to_wide(bytes: &[u8]) -> Vec<u16> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(s) => {
                out.extend(s.encode_utf16());
                break;
            }
            Err(e) => {
                let (ok, bad) = rest.split_at(e.valid_up_to());
                out.extend(std::str::from_utf8(ok).unwrap().encode_utf16());
                if bad.len() >= 3 && bad[0] == 0xED {
                    out.push(0xD000 | ((bad[1] as u16 & 0x3F) << 6) | (bad[2] as u16 & 0x3F));
                    rest = &bad[3..];
                } else {
                    out.push(0xFFFD);
                    rest = &bad[1..];
                }
            }
        }
    }
    out
}

/// Identifiant d'extension réservé : fichier sans extension (ou extension trop exotique).
pub const NO_EXT: u16 = 0;
const MAX_EXT: usize = 16;

/// Table d'extensions : chaque extension devient un entier 16 bits.
/// Les statistiques par type sont ensuite de simples additions dans un tableau.
#[derive(Clone)]
pub struct ExtTable {
    ids: HashMap<Box<[u8]>, u16>,
    pub list: Vec<Box<[u8]>>,
}

impl Default for ExtTable {
    fn default() -> Self {
        Self { ids: HashMap::new(), list: vec![Box::default()] }
    }
}

impl ExtTable {
    pub fn of_name(&mut self, name: &[u8]) -> u16 {
        let tail = &name[name.len().saturating_sub(MAX_EXT + 1)..];
        let Some(p) = tail.iter().rposition(|&b| b == b'.') else { return NO_EXT };
        // « .bashrc » n'a pas d'extension
        if tail.len() == name.len() && p == 0 {
            return NO_EXT;
        }
        let ext = &tail[p + 1..];
        let mut low = [0u8; MAX_EXT];
        low[..ext.len()].copy_from_slice(ext);
        low.make_ascii_lowercase();
        self.intern(&low[..ext.len()])
    }

    pub fn intern(&mut self, ext: &[u8]) -> u16 {
        if ext.is_empty() {
            return NO_EXT;
        }
        if let Some(&id) = self.ids.get(ext) {
            return id;
        }
        if self.list.len() > u16::MAX as usize {
            return NO_EXT;
        }
        let id = self.list.len() as u16;
        self.list.push(ext.into());
        self.ids.insert(ext.into(), id);
        id
    }
}

/// FILETIME (100 ns depuis 1601) vers secondes Unix, borné à 32 bits.
pub fn filetime_to_unix(ft: u64) -> u32 {
    (ft / 10_000_000).saturating_sub(11_644_473_600).min(u32::MAX as u64) as u32
}

/// Dernier signe d'activité, en jours depuis 1970. `DAY_UNKNOWN` (donc « récent ») si aucune date n'est exploitable.
pub const DAY_UNKNOWN: u16 = u16::MAX;
pub fn last_day(secs: impl IntoIterator<Item = u32>) -> u16 {
    match secs.into_iter().max().unwrap_or(0) {
        0 => DAY_UNKNOWN,
        s => (s / 86_400) as u16,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wtf8_roundtrip() {
        for w in [
            "été 😀.txt".encode_utf16().collect::<Vec<_>>(),
            vec![0x41, 0xD800, 0x42],
            vec![0xDFFF, 0xD801],
        ] {
            let mut b = vec![];
            push_wtf8(w.iter().copied(), &mut b);
            assert_eq!(wtf8_to_wide(&b), w);
        }
    }

    #[test]
    fn extensions() {
        let mut t = ExtTable::default();
        let a = t.of_name(b"photo.JPG");
        assert_eq!(a, t.of_name(b"x.y.jpg"));
        assert_ne!(a, NO_EXT);
        for n in [&b".bashrc"[..], b"README", b"fin.", b"x.abcdefghijklmnopqrstuvwxyz", b""] {
            assert_eq!(t.of_name(n), NO_EXT);
        }
    }
}
