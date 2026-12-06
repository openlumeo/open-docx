//! Sequence comparison for `compare`: word tokens, a longest-common-
//! subsequence diff, and an alignment of blocks that pairs similar ones.

/// Cells of the largest table a comparison builds (about 16 MB).
const MAX_CELLS: usize = 16_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tag {
    Equal,
    /// `a[a0..a1]` was replaced by `b[b0..b1]`; one side may be empty.
    Changed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Op {
    pub tag: Tag,
    pub a0: usize,
    pub a1: usize,
    pub b0: usize,
    pub b1: usize,
}

/// The differences between two sequences as alternating equal and changed
/// stretches (neighbouring changes are one stretch).
pub(super) fn opcodes<T: PartialEq>(a: &[T], b: &[T]) -> Vec<Op> {
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        suf += 1;
    }
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let (n, m) = (ma.len(), mb.len());
    // matched pairs of the middle, in order
    let mut pairs: Vec<(usize, usize)> = vec![];
    if n > 0 && m > 0 && n.saturating_mul(m) <= MAX_CELLS {
        let w = m + 1;
        let mut len = vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                len[i * w + j] = if ma[i] == mb[j] {
                    len[(i + 1) * w + j + 1] + 1
                } else {
                    len[(i + 1) * w + j].max(len[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if ma[i] == mb[j] {
                pairs.push((i, j));
                i += 1;
                j += 1;
            } else if len[(i + 1) * w + j] >= len[i * w + j + 1] {
                i += 1;
            } else {
                j += 1;
            }
        }
    }
    let mut out: Vec<Op> = vec![];
    let mut push = |tag: Tag, a0: usize, a1: usize, b0: usize, b1: usize| {
        if a0 == a1 && b0 == b1 {
            return;
        }
        if let Some(last) = out.last_mut() {
            if last.tag == tag && last.a1 == a0 && last.b1 == b0 {
                last.a1 = a1;
                last.b1 = b1;
                return;
            }
        }
        out.push(Op {
            tag,
            a0,
            a1,
            b0,
            b1,
        });
    };
    push(Tag::Equal, 0, pre, 0, pre);
    let (mut i, mut j) = (0, 0);
    for (pi, pj) in pairs {
        push(Tag::Changed, pre + i, pre + pi, pre + j, pre + pj);
        push(Tag::Equal, pre + pi, pre + pi + 1, pre + pj, pre + pj + 1);
        i = pi + 1;
        j = pj + 1;
    }
    push(Tag::Changed, pre + i, pre + n, pre + j, pre + m);
    push(Tag::Equal, a.len() - suf, a.len(), b.len() - suf, b.len());
    out
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Split text into tokens: words, runs of white space, single other
/// characters. Each of the byte ranges in `whole` is one token.
pub(super) fn tokens(s: &str, whole: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut out = vec![];
    let mut at = 0;
    let mut next_whole = 0;
    while at < s.len() {
        while next_whole < whole.len() && whole[next_whole].1 <= at {
            next_whole += 1;
        }
        if let Some(&(ws, we)) = whole.get(next_whole).filter(|w| w.0 == at) {
            out.push((ws, we));
            at = we;
            continue;
        }
        let limit = whole.get(next_whole).map_or(s.len(), |w| w.0);
        let first = s[at..].chars().next().expect("at < len");
        let mut end = at + first.len_utf8();
        if is_word(first) || first.is_whitespace() {
            let same = |c: char| {
                if is_word(first) {
                    is_word(c)
                } else {
                    c.is_whitespace()
                }
            };
            let rest = &s[end..limit];
            let mut chars = rest.char_indices().peekable();
            while let Some((i, c)) = chars.next() {
                // 2,000 and 3.5 are one number; don't is one word
                let joins = is_word(first)
                    && matches!(c, ',' | '.' | '\'' | '\u{2019}')
                    && chars.peek().is_some_and(|&(_, n)| {
                        let before = rest[..i].chars().next_back().unwrap_or(first);
                        if matches!(c, ',' | '.') {
                            before.is_ascii_digit() && n.is_ascii_digit()
                        } else {
                            before.is_alphabetic() && n.is_alphabetic()
                        }
                    });
                if !(same(c) || joins) {
                    break;
                }
                end += c.len_utf8();
            }
        }
        out.push((at, end.min(limit).max(at + first.len_utf8())));
        at = out.last().expect("just pushed").1;
    }
    out
}

/// The words of a text as sorted hashes, to measure how alike two texts are.
pub(super) fn word_bag(text: &str) -> Vec<u64> {
    let mut bag: Vec<u64> = text
        .split(|c: char| !is_word(c))
        .filter(|w| !w.is_empty())
        .map(|w| {
            // FNV-1a over the lower-cased word
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for c in w.chars().flat_map(char::to_lowercase) {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    h ^= u64::from(b);
                    h = h.wrapping_mul(0x0100_0000_01b3);
                }
            }
            h
        })
        .collect();
    bag.sort_unstable();
    bag
}

/// Share of words two texts have in common, 0..=1000 (Dice coefficient).
pub(super) fn likeness(a: &[u64], b: &[u64]) -> u32 {
    if a.is_empty() || b.is_empty() {
        return 0;
    }
    let (mut i, mut j, mut both) = (0, 0, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Equal => {
                both += 1;
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
        }
    }
    (2000 * both / (a.len() + b.len())) as u32
}

/// Align two sequences of `n` and `m` blocks. `score(i, j)` says how well
/// block `i` of the first pairs with block `j` of the second (0: not at
/// all). Returns the merged sequence: a pair, a block only in the first
/// (`(Some, None)`) or only in the second. Between two pairs, the blocks of
/// the first sequence come before those of the second. `None` when the
/// comparison would be too large.
pub(super) fn align(
    n: usize,
    m: usize,
    score: &dyn Fn(usize, usize) -> u32,
) -> Option<Vec<(Option<usize>, Option<usize>)>> {
    if n.saturating_mul(m) > MAX_CELLS {
        return None;
    }
    let w = m + 1;
    // 0: pair, 1: skip the first sequence's block, 2: skip the second's
    let mut step = vec![1u8; (n + 1) * w];
    let mut below = vec![0u32; w];
    let mut row = vec![0u32; w];
    for i in (0..n).rev() {
        row[m] = 0;
        for j in (0..m).rev() {
            let s = score(i, j);
            let pair = if s > 0 { s + below[j + 1] } else { 0 };
            let (skip_a, skip_b) = (below[j], row[j + 1]);
            let (best, dir) = if s > 0 && pair >= skip_a && pair >= skip_b {
                (pair, 0)
            } else if skip_a >= skip_b {
                (skip_a, 1)
            } else {
                (skip_b, 2)
            };
            row[j] = best;
            step[i * w + j] = dir;
        }
        std::mem::swap(&mut row, &mut below);
    }
    let mut out = vec![];
    let (mut i, mut j) = (0, 0);
    let (mut only_a, mut only_b): (Vec<usize>, Vec<usize>) = (vec![], vec![]);
    let flush = |out: &mut Vec<(Option<usize>, Option<usize>)>,
                 only_a: &mut Vec<usize>,
                 only_b: &mut Vec<usize>| {
        out.extend(only_a.drain(..).map(|x| (Some(x), None)));
        out.extend(only_b.drain(..).map(|x| (None, Some(x))));
    };
    while i < n || j < m {
        let dir = if i == n {
            2
        } else if j == m {
            1
        } else {
            step[i * w + j]
        };
        match dir {
            0 => {
                flush(&mut out, &mut only_a, &mut only_b);
                out.push((Some(i), Some(j)));
                i += 1;
                j += 1;
            }
            1 => {
                only_a.push(i);
                i += 1;
            }
            _ => {
                only_b.push(j);
                j += 1;
            }
        }
    }
    flush(&mut out, &mut only_a, &mut only_b);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<&str> {
        tokens(s, &[]).into_iter().map(|(a, b)| &s[a..b]).collect()
    }

    #[test]
    fn text_is_split_into_words_spaces_and_marks() {
        assert_eq!(
            words("Pay $2,000 by  May."),
            ["Pay", " ", "$", "2,000", " ", "by", "  ", "May", "."]
        );
        assert_eq!(
            words("It's 3.5, no."),
            ["It's", " ", "3.5", ",", " ", "no", "."]
        );
        let s = "a\u{e000}xy z";
        let t: Vec<&str> = tokens(s, &[(1, 6)])
            .into_iter()
            .map(|(a, b)| &s[a..b])
            .collect();
        assert_eq!(t, ["a", "\u{e000}xy", " ", "z"]);
        assert!(words("").is_empty());
    }

    #[test]
    fn opcodes_cover_both_sequences() {
        let a = words("Either party must give 30 days of notice");
        let b = words("Either party must give 45 business days of notice");
        let ops = opcodes(&a, &b);
        let changed: Vec<(String, String)> = ops
            .iter()
            .filter(|o| o.tag == Tag::Changed)
            .map(|o| (a[o.a0..o.a1].concat(), b[o.b0..o.b1].concat()))
            .collect();
        assert_eq!(changed, [("30".to_string(), "45 business".to_string())]);
        assert_eq!(ops.first().unwrap().a0, 0);
        assert_eq!(ops.last().unwrap().a1, a.len());
        assert_eq!(ops.last().unwrap().b1, b.len());
        assert_eq!(opcodes::<u8>(&[], &[]), vec![]);
        let all = opcodes(&[1, 2], &[3]);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].tag, Tag::Changed);
        assert_eq!(opcodes(&[1, 2], &[1, 2])[0].tag, Tag::Equal);
    }

    #[test]
    fn blocks_pair_with_the_one_they_resemble() {
        // three identical clauses, the middle one changed
        let a = ["x 30 y", "x 30 y", "x 30 y"];
        let b = ["x 30 y", "x 45 y", "x 30 y"];
        let score = |i: usize, j: usize| -> u32 {
            if a[i] == b[j] {
                1000
            } else {
                let l = likeness(&word_bag(a[i]), &word_bag(b[j]));
                if l >= 500 {
                    l * 6 / 10
                } else {
                    0
                }
            }
        };
        let al = align(3, 3, &score).unwrap();
        assert_eq!(
            al,
            [(Some(0), Some(0)), (Some(1), Some(1)), (Some(2), Some(2))]
        );
        // a deletion and an insertion in different places
        let a = ["a", "gone", "b"];
        let b = ["a", "b", "new"];
        let score = |i: usize, j: usize| u32::from(a[i] == b[j]) * 1000;
        assert_eq!(
            align(3, 3, &score).unwrap(),
            [
                (Some(0), Some(0)),
                (Some(1), None),
                (Some(2), Some(1)),
                (None, Some(2))
            ]
        );
        assert_eq!(
            likeness(&word_bag("Row A delete"), &word_bag("row a DELETE")),
            1000
        );
        assert_eq!(likeness(&word_bag(""), &word_bag("x")), 0);
    }
}
