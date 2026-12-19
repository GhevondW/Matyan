//! Line diffs for the description views of the conflict review (ui.md section 6.3): the two
//! versions side by side with overlapping hunks marked, the text with conflict markers, and a
//! diff of each side against the common base.
//!
//! The chunks follow merge3 of format.md section 8.5 (the same fixed longest common
//! subsequence), so the overlapping hunks shown are the ones the fold found.

use matyan_core::merge3::lines;

/// Above this `len(O) × max(len(A), len(B))` the views don't match lines: the whole text is one
/// chunk. Lower than the fold's bound, to keep the UI's memory small.
const MAX_COST: u64 = 4_194_304;

/// A stretch of the three texts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk<'a> {
    /// The same lines in the base and both versions.
    Stable(Vec<&'a str>),
    /// Lines that differ. `overlap` when both sides changed them differently.
    Changed {
        base: Vec<&'a str>,
        a: Vec<&'a str>,
        b: Vec<&'a str>,
        overlap: bool,
    },
}

/// The chunks of `merge3(base, a, b)`.
pub fn chunks<'t>(base: &'t str, a: &'t str, b: &'t str) -> Vec<Chunk<'t>> {
    let (o, la, lb) = (lines(base), lines(a), lines(b));
    let cost = o.len() as u64 * la.len().max(lb.len()) as u64;
    if cost > MAX_COST {
        if a == b {
            return vec![Chunk::Stable(la)];
        }
        let overlap = a != base && b != base;
        return vec![Chunk::Changed {
            base: o,
            a: la,
            b: lb,
            overlap,
        }];
    }
    let ma = matches(&o, &la);
    let mb = matches(&o, &lb);
    let mut out: Vec<Chunk<'t>> = Vec::new();
    let (mut x, mut y, mut z) = (0, 0, 0);
    loop {
        let mut stable = Vec::new();
        while x < o.len() && ma[x] == Some(y) && mb[x] == Some(z) {
            stable.push(o[x]);
            x += 1;
            y += 1;
            z += 1;
        }
        if !stable.is_empty() {
            out.push(Chunk::Stable(stable));
        }
        if x == o.len() && y == la.len() && z == lb.len() {
            break;
        }
        let k = (x..o.len()).find(|&k| ma[k].is_some() && mb[k].is_some());
        let (x2, y2, z2) = match k {
            Some(k) => (k, ma[k].unwrap_or(la.len()), mb[k].unwrap_or(lb.len())),
            None => (o.len(), la.len(), lb.len()),
        };
        let (co, ca, cb) = (&o[x..x2], &la[y..y2], &lb[z..z2]);
        let overlap = ca != co && cb != co && ca != cb;
        if ca == cb && ca != co {
            // Both made the same change: no conflict, and both sides show it.
            out.push(Chunk::Changed {
                base: co.to_vec(),
                a: ca.to_vec(),
                b: cb.to_vec(),
                overlap: false,
            });
        } else if ca != co || cb != co {
            out.push(Chunk::Changed {
                base: co.to_vec(),
                a: ca.to_vec(),
                b: cb.to_vec(),
                overlap,
            });
        }
        (x, y, z) = (x2, y2, z2);
    }
    out
}

/// The `matches` function of format.md section 8.5: one fixed longest common subsequence.
fn matches(a: &[&str], b: &[&str]) -> Vec<Option<usize>> {
    let (n, m) = (a.len(), b.len());
    let w = m + 1;
    let mut l = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            l[i * w + j] = if a[i] == b[j] {
                l[(i + 1) * w + j + 1] + 1
            } else {
                l[(i + 1) * w + j].max(l[i * w + j + 1])
            };
        }
    }
    let mut out = vec![None; n];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            out[i] = Some(j);
            i += 1;
            j += 1;
        } else if l[(i + 1) * w + j] >= l[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// The labels of the two sides in conflict markers, as `matyan resolve --edit` writes them:
/// `a laptop/claude-code#k3m9x2tw (ours)`.
pub struct MarkerLabels<'s> {
    pub a: &'s str,
    pub b: &'s str,
}

/// The merged text with each overlapping hunk between `<<<<<<<`, `|||||||`, `=======` and
/// `>>>>>>>` markers (cli.md section 6.14). Non-overlapping changes are merged as merge3 does.
pub fn with_markers(base: &str, a: &str, b: &str, labels: &MarkerLabels<'_>) -> String {
    let mut out = String::new();
    for chunk in chunks(base, a, b) {
        match chunk {
            Chunk::Stable(ls) => ls.iter().for_each(|l| out.push_str(l)),
            Chunk::Changed {
                base: co,
                a: ca,
                b: cb,
                overlap,
            } => {
                if !overlap {
                    let side = if ca == co { &cb } else { &ca };
                    side.iter().for_each(|l| out.push_str(l));
                    continue;
                }
                ensure_newline(&mut out);
                out.push_str(&format!("<<<<<<< {}\n", labels.a));
                push_lines(&mut out, &ca);
                out.push_str("||||||| base\n");
                push_lines(&mut out, &co);
                out.push_str("=======\n");
                push_lines(&mut out, &cb);
                out.push_str(&format!(">>>>>>> {}\n", labels.b));
            }
        }
    }
    out
}

fn ensure_newline(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn push_lines(out: &mut String, ls: &[&str]) {
    for l in ls {
        out.push_str(l);
    }
    ensure_newline(out);
}

/// Whether a text still has a conflict marker line.
pub fn has_markers(text: &str) -> bool {
    text.lines().any(|l| {
        l.starts_with("<<<<<<<")
            || l.starts_with("|||||||")
            || l.starts_with(">>>>>>>")
            || l.trim_end() == "======="
    })
}

/// One line of a diff against the base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLine<'a> {
    Same(&'a str),
    Removed(&'a str),
    Added(&'a str),
}

/// The lines of `side` against `base`: removed lines first in each changed stretch.
pub fn diff<'t>(base: &'t str, side: &'t str) -> Vec<DiffLine<'t>> {
    let (o, s) = (lines(base), lines(side));
    if o.len() as u64 * s.len() as u64 > MAX_COST {
        let mut out: Vec<DiffLine<'t>> = o.iter().map(|l| DiffLine::Removed(l)).collect();
        out.extend(s.iter().map(|l| DiffLine::Added(l)));
        return out;
    }
    let m = matches(&o, &s);
    let mut out = Vec::new();
    let mut j = 0;
    for (i, line) in o.iter().enumerate() {
        match m[i] {
            Some(k) => {
                out.extend(s[j..k].iter().map(|l| DiffLine::Added(l)));
                out.push(DiffLine::Same(line));
                j = k + 1;
            }
            None => out.push(DiffLine::Removed(line)),
        }
    }
    out.extend(s[j..].iter().map(|l| DiffLine::Added(l)));
    // Show removals before additions within a stretch.
    let mut sorted = Vec::with_capacity(out.len());
    let mut stretch: Vec<DiffLine<'t>> = Vec::new();
    for d in out {
        if let DiffLine::Same(_) = d {
            stretch.sort_by_key(|d| matches!(d, DiffLine::Added(_)));
            sorted.append(&mut stretch);
            sorted.push(d);
        } else {
            stretch.push(d);
        }
    }
    stretch.sort_by_key(|d| matches!(d, DiffLine::Added(_)));
    sorted.append(&mut stretch);
    sorted
}

#[cfg(test)]
mod tests {
    use super::*;
    use matyan_core::merge3::merge3;

    const BASE: &str = "intro\n- [ ] one\n- [ ] two\nend\n";
    const A: &str = "intro\n- [x] one\n- [ ] two\nend\n";
    const B: &str = "intro\n- [ ] one!\n- [ ] two\nend\nmore\n";

    #[test]
    fn chunks_mark_the_overlap() {
        let cs = chunks(BASE, A, B);
        let overlaps: Vec<bool> = cs
            .iter()
            .filter_map(|c| match c {
                Chunk::Changed { overlap, .. } => Some(*overlap),
                Chunk::Stable(_) => None,
            })
            .collect();
        assert_eq!(overlaps, vec![true, false]);
    }

    #[test]
    fn markers_match_merge3_without_them() {
        let labels = MarkerLabels {
            a: "a laptop/x (ours)",
            b: "b desk/y (theirs)",
        };
        let marked = with_markers(BASE, A, B, &labels);
        assert_eq!(
            marked,
            "intro\n<<<<<<< a laptop/x (ours)\n- [x] one\n||||||| base\n- [ ] one\n=======\n\
             - [ ] one!\n>>>>>>> b desk/y (theirs)\n- [ ] two\nend\nmore\n"
        );
        assert!(has_markers(&marked));
        // Taking theirs in every hunk gives merge3's result.
        let (merged, overlap) = merge3(BASE, A, B);
        assert!(overlap);
        assert_eq!(merged, "intro\n- [ ] one!\n- [ ] two\nend\nmore\n");
        assert!(!has_markers(&merged));
    }

    #[test]
    fn diff_against_base() {
        let d = diff(BASE, A);
        assert_eq!(
            d,
            vec![
                DiffLine::Same("intro\n"),
                DiffLine::Removed("- [ ] one\n"),
                DiffLine::Added("- [x] one\n"),
                DiffLine::Same("- [ ] two\n"),
                DiffLine::Same("end\n"),
            ]
        );
    }
}
