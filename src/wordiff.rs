//! Word-level diff: in a run of removed lines followed by added lines, the k-th removed line is
//! paired with the k-th added one and the words that differ between them are marked (byte
//! ranges into `DiffLine::text`), so the diff view can highlight what changed inside a line.
//! Pure, unit-tested.

use crate::git::{DiffLine, LineKind};
use std::ops::Range;

/// Lines longer than this (in tokens) aren't compared.
const MAX_TOKENS: usize = 400;
/// Lines compared per diff at most.
const MAX_PAIRS: usize = 3_000;

fn tokens(s: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let mut end = i + c.len_utf8();
        if word(c) || c.is_whitespace() {
            let same = |x: char| if word(c) { word(x) } else { x.is_whitespace() };
            while let Some(&(j, x)) = it.peek() {
                if !same(x) {
                    break;
                }
                end = j + x.len_utf8();
                it.next();
            }
        }
        out.push(i..end);
    }
    out
}

/// Byte ranges of `a` and of `b` that aren't in their longest common token sequence.
/// `None` when the lines share nothing but whitespace (all of it changed — nothing to point at).
/// Changed byte ranges of the old line and of the new line.
pub type Changed = (Vec<Range<usize>>, Vec<Range<usize>>);

pub fn changed(a: &str, b: &str) -> Option<Changed> {
    let (ta, tb) = (tokens(a), tokens(b));
    if ta.len() > MAX_TOKENS || tb.len() > MAX_TOKENS {
        return None;
    }
    let (n, m) = (ta.len(), tb.len());
    // LCS table (suffix form)
    let mut dp = vec![0u16; (n + 1) * (m + 1)];
    let at = |i: usize, j: usize| i * (m + 1) + j;
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[at(i, j)] = if a[ta[i].clone()] == b[tb[j].clone()] {
                dp[at(i + 1, j + 1)] + 1
            } else {
                dp[at(i + 1, j)].max(dp[at(i, j + 1)])
            };
        }
    }
    let (mut keep_a, mut keep_b) = (vec![false; n], vec![false; m]);
    let (mut i, mut j) = (0, 0);
    let mut shared_words = false;
    while i < n && j < m {
        if a[ta[i].clone()] == b[tb[j].clone()] {
            keep_a[i] = true;
            keep_b[j] = true;
            shared_words |= !a[ta[i].clone()].trim().is_empty();
            i += 1;
            j += 1;
        } else if dp[at(i + 1, j)] >= dp[at(i, j + 1)] {
            i += 1;
        } else {
            j += 1;
        }
    }
    if !shared_words {
        return None;
    }
    let ranges = |t: &[Range<usize>], keep: &[bool]| {
        let mut out: Vec<Range<usize>> = Vec::new();
        for (r, k) in t.iter().zip(keep) {
            if *k {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.end == r.start => last.end = r.end,
                _ => out.push(r.clone()),
            }
        }
        out
    };
    Some((ranges(&ta, &keep_a), ranges(&tb, &keep_b)))
}

/// Per line of a diff: the changed byte ranges (empty for lines without a partner).
pub fn for_lines(lines: &[DiffLine]) -> Vec<Vec<Range<usize>>> {
    let mut out = vec![Vec::new(); lines.len()];
    let mut pairs = 0;
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind != LineKind::Removed {
            i += 1;
            continue;
        }
        let del_start = i;
        while i < lines.len() && lines[i].kind == LineKind::Removed {
            i += 1;
        }
        let add_start = i;
        while i < lines.len() && lines[i].kind == LineKind::Added {
            i += 1;
        }
        let (dels, adds) = (add_start - del_start, i - add_start);
        for k in 0..dels.min(adds) {
            if pairs >= MAX_PAIRS {
                return out;
            }
            pairs += 1;
            let (d, a) = (del_start + k, add_start + k);
            if let Some((rd, ra)) = changed(&lines[d].text, &lines[a].text) {
                out[d] = rd;
                out[a] = ra;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_changed_words() {
        let (a, b) = changed("let total = price * 2;", "let total = price * qty;").unwrap();
        assert_eq!((a.len(), a[0].clone()), (1, 20..21));
        assert_eq!((b.len(), b[0].clone()), (1, 20..23));
        let (a, b) = changed("ราคา 100 บาท", "ราคา 120 บาท").unwrap();
        assert_eq!(&"ราคา 100 บาท"[a[0].clone()], "100");
        assert_eq!(&"ราคา 120 บาท"[b[0].clone()], "120");
        // nothing in common → nothing to point at
        assert!(changed("foo()", "bar").is_none());
        // identical lines → no ranges
        assert_eq!(changed("same", "same").unwrap(), (vec![], vec![]));
    }

    #[test]
    fn pairs_removed_and_added_lines() {
        let l = |kind, text: &str| DiffLine {
            kind,
            old_no: None,
            new_no: None,
            text: text.into(),
            raw: text.as_bytes().to_vec(),
        };
        let lines = vec![
            l(LineKind::Context, "fn main() {"),
            l(LineKind::Removed, "    let a = 1;"),
            l(LineKind::Removed, "    let b = 2;"),
            l(LineKind::Added, "    let a = 10;"),
            l(LineKind::Context, "}"),
        ];
        let w = for_lines(&lines);
        assert_eq!(w[1].first(), Some(&(12..13)));
        assert_eq!(w[3].first(), Some(&(12..14)));
        assert!(w[2].is_empty() && w[0].is_empty());
    }
}
