//! Words for people.

/// Text another device chose, made safe to show: no control characters, no reversing the reading order, not endless.
pub fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(200)
        .collect()
}

/// A size as people read it: `2.1 GB`.
pub fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let step = (count.max(1).ilog10() / 3).min(4);
    format!("{:.*} {}", usize::from(step > 0), count as f64 / 1000f64.powi(step as i32), UNITS[step as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaned_text_is_safe_to_show() {
        for (name, text, expected) in [
            ("plain", "Ali's Mac", "Ali's Mac"),
            ("accents and scripts stay", "Zoë 電腦", "Zoë 電腦"),
            ("terminal escape", "\x1b[2Jhi\r\n", "[2Jhi"),
            ("reversed extension", "a\u{202e}gpj.exe", "agpj.exe"),
        ] {
            assert_eq!(clean(text), expected, "{name}");
        }
        assert_eq!(clean(&"a".repeat(1000)).len(), 200, "endless");
    }

    #[test]
    fn sizes_read_well() {
        for (count, expected) in [(0, "0 B"), (999, "999 B"), (1000, "1.0 kB"), (2_147_483_648, "2.1 GB")] {
            assert_eq!(bytes(count), expected);
        }
        assert_eq!(bytes(u64::MAX), "18446744.1 TB");
    }
}
