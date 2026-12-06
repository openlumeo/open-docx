//! Text matching: exact, or "normalized" (folded).
//!
//! Folding makes two spellings of the same words compare equal:
//! - letter case is ignored;
//! - any run of whitespace (space, TAB, line break, no-break space, narrow
//!   and figure spaces) is one space;
//! - every hyphen and dash (`-`, U+2010 to U+2015, U+2212, the no-break
//!   hyphen) is `-`, and soft hyphens vanish;
//! - curly, low and angle quotes and primes are `'` or `"`;
//! - the ellipsis character is three dots.
//!
//! A folded match is reported as a byte range of the original text, so the
//! caller edits exactly the characters that matched.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchMode {
    Exact,
    Normalized,
}

impl MatchMode {
    pub fn parse(s: &str) -> Option<MatchMode> {
        match s {
            "exact" => Some(MatchMode::Exact),
            "normalized" => Some(MatchMode::Normalized),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            MatchMode::Exact => "exact",
            MatchMode::Normalized => "normalized",
        }
    }
}

/// Folded text with, for every folded character, the byte range of the
/// original text it came from.
#[derive(Debug, Clone, Default)]
pub struct Folded {
    pub text: String,
    /// (byte offset in `text`, raw start, raw end), one entry per folded char.
    map: Vec<(usize, usize, usize)>,
}

fn is_dash(c: char) -> bool {
    matches!(
        c,
        '-' | '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{fe58}' | '\u{fe63}' | '\u{ff0d}'
    )
}

fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{200b}'
}

pub fn fold(raw: &str) -> Folded {
    let mut out = Folded::default();
    let mut chars = raw.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        let end = i + c.len_utf8();
        if is_space(c) {
            let mut stop = end;
            while let Some(&(j, n)) = chars.peek() {
                if !is_space(n) {
                    break;
                }
                stop = j + n.len_utf8();
                chars.next();
            }
            out.map.push((out.text.len(), i, stop));
            out.text.push(' ');
            continue;
        }
        let emit = |s: &str, out: &mut Folded| {
            for ch in s.chars() {
                out.map.push((out.text.len(), i, end));
                out.text.push(ch);
            }
        };
        match c {
            '\u{ad}' => {}
            c if is_dash(c) => emit("-", &mut out),
            '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}' | '\u{2032}' | '`' | '\u{b4}' => {
                emit("'", &mut out)
            }
            '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{201f}' | '\u{2033}' | '\u{ab}'
            | '\u{bb}' => emit("\"", &mut out),
            '\u{2026}' => emit("...", &mut out),
            c => {
                let lower: String = c.to_lowercase().collect();
                emit(&lower, &mut out);
            }
        }
    }
    out
}

impl Folded {
    /// Byte range of the original text for bytes `start..end` of the folded text.
    pub fn raw_range(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        let first = self.map.binary_search_by_key(&start, |e| e.0).ok()?;
        let last = match self.map.binary_search_by_key(&end, |e| e.0) {
            Ok(i) => i.checked_sub(1)?,
            Err(i) if i == self.map.len() && end == self.text.len() => i.checked_sub(1)?,
            Err(_) => return None,
        };
        if last < first {
            return None;
        }
        Some((self.map[first].1, self.map[last].2))
    }
}

/// True when two strings are the same after folding.
pub fn same_folded(a: &str, b: &str) -> bool {
    fold(a).text.trim() == fold(b).text.trim()
}

/// Non-overlapping matches of `needle` in `hay`, as byte ranges of `hay`.
pub fn find_all(hay: &str, needle: &str, mode: MatchMode) -> Vec<(usize, usize)> {
    let mut out = vec![];
    if needle.is_empty() {
        return out;
    }
    match mode {
        MatchMode::Exact => {
            let mut from = 0;
            while let Some(i) = hay[from..].find(needle) {
                let s = from + i;
                out.push((s, s + needle.len()));
                from = s + needle.len();
            }
        }
        MatchMode::Normalized => {
            let h = fold(hay);
            let n = fold(needle).text;
            if n.is_empty() {
                return out;
            }
            let mut from = 0;
            while let Some(i) = h.text[from..].find(&n) {
                let s = from + i;
                let e = s + n.len();
                if let Some(range) = h.raw_range(s, e) {
                    // a folded match can start inside a whitespace run that an
                    // earlier match already consumed; ranges never overlap
                    if out.last().is_none_or(|l: &(usize, usize)| l.1 <= range.0) {
                        out.push(range);
                    }
                }
                from = e;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_ignores_case_spacing_dashes_and_quotes() {
        let hay = "Supplier: NORTHSTAR\u{a0}SERVICES\u{2014}UK \u{201c}x\u{201d}";
        let m = find_all(hay, "Northstar Services-UK", MatchMode::Normalized);
        assert_eq!(m.len(), 1);
        assert_eq!(&hay[m[0].0..m[0].1], "NORTHSTAR\u{a0}SERVICES\u{2014}UK");
        assert!(find_all(hay, "Northstar Services-UK", MatchMode::Exact).is_empty());
        assert_eq!(find_all(hay, "\"X\"", MatchMode::Normalized).len(), 1);
    }

    #[test]
    fn whitespace_runs_and_expansions_map_back_to_whole_characters() {
        let hay = "a \t\n b\u{2026}STRASSE co\u{ad}op";
        let m = find_all(hay, "a b...strasse coop", MatchMode::Normalized);
        assert_eq!(m, vec![(0, hay.len())]);
        let m = find_all("x  y  x  y", "x y", MatchMode::Normalized);
        assert_eq!(m, vec![(0, 4), (6, 10)]);
    }

    #[test]
    fn exact_matches_do_not_overlap() {
        assert_eq!(
            find_all("aaaa", "aa", MatchMode::Exact),
            vec![(0, 2), (2, 4)]
        );
        assert!(find_all("abc", "", MatchMode::Exact).is_empty());
    }
}
