pub use dirscope_core::export::{decimal, human};
use dirscope_core::{lang::tr, tf};

/// 1234567 → « 1 234 567 » ou « 1,234,567 »
pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(tr('\u{a0}', ','));
        }
        out.push(c);
    }
    out
}

/// Date civile UTC (algorithme de Howard Hinnant).
pub fn date(secs: u32) -> String {
    if secs == 0 {
        return String::new();
    }
    let z = secs as i64 / 86400 + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    tf!("{d:02}/{m:02}/{y}", "{y}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(count(1234567), "1\u{a0}234\u{a0}567");
        assert_eq!(count(12), "12");
        assert_eq!(date(1_700_000_000), "14/11/2023");
        assert_eq!(date(1_709_164_800), "29/02/2024");
        assert_eq!(human(1023), "1023 o");
        assert_eq!(human(1536), "1,5 Kio");
        assert_eq!(human((1 << 20) - 1), "1,0 Mio");
    }
}
