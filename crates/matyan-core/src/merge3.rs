//! The line-based 3-way merge of descriptions, exactly as specified in format.md section 8.5,
//! including its cost bound.

use std::collections::HashMap;

/// Above this `len(O) × max(len(A), len(B))`, merge3 doesn't match lines (format.md 8.5).
pub const MAX_COST: u64 = 16_777_216;

const NONE: usize = usize::MAX;

/// Splits a text into lines: maximal substrings ending in `\n` (the `\n` included), and the
/// trailing text after the last `\n` if it is not empty.
pub fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// `merge3(base, ours, theirs)`: the merged text, and whether the two sides overlapped (then the
/// later side, `theirs`, wins the overlapping hunks).
pub fn merge3(base: &str, ours: &str, theirs: &str) -> (String, bool) {
    // The three trivial cases. The full algorithm returns exactly these too (and the cost bound
    // states them), so answering them first changes nothing but the speed.
    if ours == theirs || theirs == base {
        return (ours.to_string(), false);
    }
    if ours == base {
        return (theirs.to_string(), false);
    }
    let (o, a, b) = (lines(base), lines(ours), lines(theirs));
    let cost = o.len() as u64 * a.len().max(b.len()) as u64;
    if cost > MAX_COST {
        return (theirs.to_string(), true);
    }
    merge_lines(&o, &a, &b)
}

/// The full algorithm of section 8.5, without the shortcuts. For tests.
#[doc(hidden)]
pub fn merge3_full(base: &str, ours: &str, theirs: &str) -> (String, bool) {
    merge_lines(&lines(base), &lines(ours), &lines(theirs))
}

/// One hunk where both sides changed the same base lines differently (merge3's overlap; the
/// later side, `theirs`, won it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overlap<'t> {
    /// The index of the hunk's first line in the merged text.
    pub out_line: usize,
    /// The index of the hunk's first line in the base.
    pub base_line: usize,
    pub base: Vec<&'t str>,
    pub ours: Vec<&'t str>,
    pub theirs: Vec<&'t str>,
}

/// The overlapping hunks of `merge3(base, ours, theirs)`, in order, as the same algorithm finds
/// them. Past the cost bound the whole texts are one hunk.
pub fn overlaps<'t>(base: &'t str, ours: &'t str, theirs: &'t str) -> Vec<Overlap<'t>> {
    if ours == theirs || theirs == base || ours == base {
        return Vec::new();
    }
    let (o, a, b) = (lines(base), lines(ours), lines(theirs));
    let cost = o.len() as u64 * a.len().max(b.len()) as u64;
    if cost > MAX_COST {
        return vec![Overlap {
            out_line: 0,
            base_line: 0,
            base: o,
            ours: a,
            theirs: b,
        }];
    }
    let mut out = Vec::new();
    walk(&o, &a, &b, |hunk| out.push(hunk));
    out
}

fn merge_lines(o: &[&str], a: &[&str], b: &[&str]) -> (String, bool) {
    let mut overlap = false;
    let merged = walk(o, a, b, |_| overlap = true);
    (merged, overlap)
}

/// The merge loop of section 8.5; `on_overlap` is called for each overlapping hunk.
fn walk<'t>(
    o: &[&'t str],
    a: &[&'t str],
    b: &[&'t str],
    mut on_overlap: impl FnMut(Overlap<'t>),
) -> String {
    // Compare lines as small integers: equal lines get equal IDs.
    let mut ids: HashMap<&str, u32> = HashMap::new();
    let oi = intern(&mut ids, o);
    let ai = intern(&mut ids, a);
    let bi = intern(&mut ids, b);
    let ma = matches(&oi, &ai);
    let mb = matches(&oi, &bi);
    let common: Vec<usize> = (0..o.len())
        .filter(|&k| ma[k] != NONE && mb[k] != NONE)
        .collect();

    let mut out: Vec<&str> = Vec::with_capacity(a.len().max(b.len()));
    let (mut x, mut y, mut z) = (0, 0, 0); // positions in O, A, B
    let mut ci = 0; // index into `common` of the smallest common key >= x
    loop {
        while x < o.len() && ma[x] == y && mb[x] == z {
            out.push(o[x]); // a stable line
            x += 1;
            y += 1;
            z += 1;
        }
        if x == o.len() && y == a.len() && z == b.len() {
            break;
        }
        while ci < common.len() && common[ci] < x {
            ci += 1;
        }
        let (x2, y2, z2) = match common.get(ci) {
            Some(&k) => (k, ma[k], mb[k]),
            None => (o.len(), a.len(), b.len()),
        };
        let (co, ca, cb) = (&oi[x..x2], &ai[y..y2], &bi[z..z2]);
        if ca == co {
            out.extend_from_slice(&b[z..z2]); // only theirs changed
        } else if cb == co {
            out.extend_from_slice(&a[y..y2]); // only ours changed
        } else if ca == cb {
            out.extend_from_slice(&a[y..y2]); // both made the same change
        } else {
            on_overlap(Overlap {
                out_line: out.len(),
                base_line: x,
                base: o[x..x2].to_vec(),
                ours: a[y..y2].to_vec(),
                theirs: b[z..z2].to_vec(),
            });
            out.extend_from_slice(&b[z..z2]); // overlap: the later one wins
        }
        (x, y, z) = (x2, y2, z2);
    }
    out.concat()
}

fn intern<'s>(ids: &mut HashMap<&'s str, u32>, lines: &[&'s str]) -> Vec<u32> {
    lines
        .iter()
        .map(|&l| {
            let next = ids.len() as u32;
            *ids.entry(l).or_insert(next)
        })
        .collect()
}

/// One fixed longest common subsequence of two line lists (format.md 8.5, `matches`): for each
/// index in `a`, the index in `b` it is matched to, or `NONE`.
fn matches(a: &[u32], b: &[u32]) -> Vec<usize> {
    let mut m = vec![NONE; a.len()];
    // A common prefix is always matched line by line: at (i, i) with a[i] == b[i] the greedy
    // walk takes the match, and the table below it depends only on the suffixes. (A common
    // suffix is not: the walk may match its lines elsewhere.)
    let p = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    for (i, slot) in m.iter_mut().enumerate().take(p) {
        *slot = i;
    }
    let (a, b) = (&a[p..], &b[p..]);
    let (n, w) = (a.len(), b.len() + 1);
    if n == 0 || w == 1 {
        return m;
    }
    // L[i][j] = length of an LCS of a[i..] and b[j..], in a flat table with rows of width w.
    // Under the cost bound min(n, m) <= 4096, so 16-bit cells are enough.
    let mut l = vec![0u16; (n + 1) * w];
    for i in (0..n).rev() {
        let (row, below) = l[i * w..(i + 2) * w].split_at_mut(w);
        let ai = a[i];
        for j in (0..w - 1).rev() {
            row[j] = if ai == b[j] {
                below[j + 1] + 1
            } else {
                below[j].max(row[j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < w - 1 {
        if a[i] == b[j] {
            m[p + i] = p + j;
            i += 1;
            j += 1;
        } else if l[(i + 1) * w + j] >= l[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_keep_their_line_feeds() {
        assert_eq!(lines(""), Vec::<&str>::new());
        assert_eq!(lines("a"), vec!["a"]);
        assert_eq!(lines("a\n\nb"), vec!["a\n", "\n", "b"]);
        assert_eq!(lines("a\n"), vec!["a\n"]);
    }

    #[test]
    fn clean_merge_and_overlap() {
        let base = "one\ntwo\nthree\n";
        assert_eq!(
            merge3(base, "zero\none\ntwo\nthree\n", "one\ntwo\nthree\nfour\n"),
            ("zero\none\ntwo\nthree\nfour\n".to_string(), false)
        );
        assert_eq!(
            merge3(base, "one\n2\nthree\n", "one\nTWO\nthree\n"),
            ("one\nTWO\nthree\n".to_string(), true)
        );
    }

    #[test]
    fn overlaps_are_the_hunks_theirs_won() {
        let base = "intro\n- [ ] step\nmiddle\nend\n";
        let ours = "intro\n- [x] step\nmiddle\nend, ours\n";
        let theirs = "intro\n- [ ] step, twice\nmiddle\nend\n";
        let h = overlaps(base, ours, theirs);
        assert_eq!(
            h,
            vec![Overlap {
                out_line: 1,
                base_line: 1,
                base: vec!["- [ ] step\n"],
                ours: vec!["- [x] step\n"],
                theirs: vec!["- [ ] step, twice\n"],
            }]
        );
        assert!(overlaps(base, ours, base).is_empty());
        assert!(overlaps(base, "intro\n", "intro\n").is_empty());
        let texts = ["", "a\n", "a\nb\n", "b\na\n", "a\nb", "x\na\nb\n"];
        for base in texts {
            for ours in texts {
                for theirs in texts {
                    assert_eq!(
                        !overlaps(base, ours, theirs).is_empty(),
                        merge3(base, ours, theirs).1,
                        "{base:?} {ours:?} {theirs:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn shortcuts_agree_with_the_full_algorithm() {
        let texts = [
            "",
            "a\n",
            "a\nb\n",
            "b\na\n",
            "a\nb",
            "x\na\nb\n",
            "a\n\nb\n",
        ];
        for base in texts {
            for ours in texts {
                for theirs in texts {
                    assert_eq!(
                        merge3(base, ours, theirs),
                        merge3_full(base, ours, theirs),
                        "{base:?} {ours:?} {theirs:?}"
                    );
                }
            }
        }
    }
}
