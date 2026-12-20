//! Conflict markers for `matyan resolve --edit` on a description conflict (cli.md section
//! 6.14): the current text with each overlapping hunk between markers, and the check that
//! refuses to save while markers remain.
//!
//! The hunks come from the same line-based 3-way merge as the fold (format.md 8.5): base =
//! the version the later edit started from, ours = candidate a's version, theirs = candidate
//! b's. Where both sides changed the same lines, the editor shows
//!
//! ```text
//! <<<<<<< a <actor> (ours|theirs)
//! <a's lines>
//! ||||||| base
//! <base lines>
//! =======
//! <b's lines>
//! >>>>>>> b <actor> (ours|theirs)
//! ```

use matyan_engine::{ConflictDto, Engine, Error, Result};

const OPEN: &str = "<<<<<<< ";
const BASE: &str = "||||||| base";
const SEP: &str = "=======";
const CLOSE: &str = ">>>>>>> ";

/// Above this many line pairs the merge doesn't match lines (format.md 8.5's cost bound).
const MAX_COST: usize = 16_777_216;

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// One longest common subsequence of `a` and `b`, as format.md 8.5's `matches`: for each
/// index of `a`, the matched index of `b`.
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

fn push_block(out: &mut String, block: &[&str]) {
    for l in block {
        out.push_str(l);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// The 3-way merge of format.md 8.5 with markers around the overlapping hunks. Returns the
/// text and whether there was an overlap; `None` past the cost bound.
pub fn merge_with_markers(
    base: &str,
    ours: &str,
    theirs: &str,
    open_label: &str,
    close_label: &str,
) -> Option<(String, bool)> {
    let (o, a, b) = (lines(base), lines(ours), lines(theirs));
    if o.len().saturating_mul(a.len().max(b.len())) > MAX_COST {
        return None;
    }
    let (ma, mb) = (matches(&o, &a), matches(&o, &b));
    let mut out = String::new();
    let mut overlap = false;
    let (mut x, mut y, mut z) = (0, 0, 0);
    loop {
        while x < o.len() && ma[x] == Some(y) && mb[x] == Some(z) {
            out.push_str(o[x]);
            x += 1;
            y += 1;
            z += 1;
        }
        if x == o.len() && y == a.len() && z == b.len() {
            break;
        }
        let next = (x..o.len()).find(|k| ma[*k].is_some() && mb[*k].is_some());
        let (x2, y2, z2) = match next {
            Some(k) => (k, ma[k].unwrap_or(a.len()), mb[k].unwrap_or(b.len())),
            None => (o.len(), a.len(), b.len()),
        };
        let (co, ca, cb) = (&o[x..x2], &a[y..y2], &b[z..z2]);
        if ca == co {
            out.extend(cb.iter().copied());
        } else if cb == co || ca == cb {
            out.extend(ca.iter().copied());
        } else {
            overlap = true;
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(&format!("{OPEN}{open_label}\n"));
            push_block(&mut out, ca);
            out.push_str(&format!("{BASE}\n"));
            push_block(&mut out, co);
            out.push_str(&format!("{SEP}\n"));
            push_block(&mut out, cb);
            out.push_str(&format!("{CLOSE}{close_label}\n"));
        }
        (x, y, z) = (x2, y2, z2);
    }
    Some((out, overlap))
}

/// The kind of conflict marker a line is, if it is one.
fn marker_kind(l: &str) -> Option<usize> {
    if l.starts_with(OPEN) {
        Some(0)
    } else if l == BASE {
        Some(1)
    } else if l == SEP {
        Some(2)
    } else if l.starts_with(CLOSE) {
        Some(3)
    } else {
        None
    }
}

/// How many marker lines of each kind a text has.
fn marker_counts(text: &str) -> [usize; 4] {
    let mut n = [0; 4];
    for k in text.lines().filter_map(marker_kind) {
        n[k] += 1;
    }
    n
}

/// Whether a text has a conflict marker line.
#[cfg(test)]
fn has_markers(text: &str) -> bool {
    text.lines().any(|l| marker_kind(l).is_some())
}

/// The text to edit for a description conflict: the current description with the overlapping
/// hunks between markers, or the current description alone when the conflict's versions no
/// longer explain it (edited since) or are too large to match.
pub fn conflict_text(e: &mut Engine, c: &ConflictDto, current: &str) -> Result<String> {
    let (Some(a), Some(b)) = (c.candidates.first(), c.candidates.get(1)) else {
        return Ok(current.to_string());
    };
    let tid = e.resolve_ticket(&c.ticket)?;
    let changes = e.index().changes_for_ticket(&tid)?;
    let change_of = |op: &str| op.split('/').next().unwrap_or("").to_string();
    let (ca, cb) = (change_of(&a.op), change_of(&b.op));
    let version = |id: &str| matyan_engine::fold::version_text(&changes, &tid, id);
    let (Some(ours), Some(theirs)) = (version(&ca), version(&cb)) else {
        return Ok(current.to_string());
    };
    // The base: the version the later edit started from.
    let base = changes
        .iter()
        .find(|r| r.id.as_str() == cb)
        .and_then(|r| {
            r.change.ops.iter().find_map(|op| match op {
                matyan_core::Op::Desc { ticket, base, .. } if *ticket == tid => base.clone(),
                _ => None,
            })
        })
        .and_then(|base| version(base.as_str()))
        .unwrap_or_default();
    if matyan_core::merge3::merge3(&base, &ours, &theirs).0 != current {
        return Ok(current.to_string());
    }
    let side = |x: &matyan_engine::CandidateDto| if x.ours { "ours" } else { "theirs" };
    let open = format!("a {} ({})", a.actor, side(a));
    let close = format!("b {} ({})", b.actor, side(b));
    Ok(merge_with_markers(&base, &ours, &theirs, &open, &close)
        .map(|(t, _)| t)
        .unwrap_or_else(|| current.to_string()))
}

/// Refuses a saved text that still has markers. Marker-like lines that the description
/// already had before the editor opened (a Markdown `=======` heading underline, a quoted
/// git conflict) are its own text, not leftovers: only more of a kind than `original` has
/// count.
pub fn check_saved(text: &str, original: &str) -> Result<()> {
    let (now, before) = (marker_counts(text), marker_counts(original));
    if now.iter().zip(before.iter()).any(|(n, b)| n > b) {
        return Err(Error::arg(
            "the edited description still has conflict markers (<<<<<<<, |||||||, =======, \
             >>>>>>>); nothing was changed. Remove them and run resolve --edit again",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_hunks_get_markers_and_the_rest_merges() {
        let base = "intro\n- [ ] step\nmiddle\nend\n";
        let ours = "intro\n- [x] step\nmiddle\nend, ours\n";
        let theirs = "intro changed\n- [ ] step, twice\nmiddle\nend\n";
        let (t, overlap) =
            merge_with_markers(base, ours, theirs, "a me (ours)", "b desk (theirs)").unwrap();
        assert!(overlap);
        assert_eq!(
            t,
            "<<<<<<< a me (ours)\nintro\n- [x] step\n||||||| base\nintro\n- [ ] step\n=======\n\
             intro changed\n- [ ] step, twice\n>>>>>>> b desk (theirs)\nmiddle\nend, ours\n"
        );
        assert!(has_markers(&t));
        assert!(!has_markers("no markers\n======= not one\n"));
        // Without an overlap there are no markers, and the text is merge3's.
        let (t, overlap) = merge_with_markers(
            base,
            "intro\n- [ ] step\nmiddle\nend, ours\n",
            theirs,
            "a",
            "b",
        )
        .unwrap();
        assert!(!overlap);
        assert_eq!(
            t,
            matyan_core::merge3::merge3(base, "intro\n- [ ] step\nmiddle\nend, ours\n", theirs).0
        );
    }

    #[test]
    fn marker_like_lines_the_description_already_had_do_not_block_saving() {
        let original = "Title\n=======\n\nBody.\n";
        // The user kept the heading and removed every marker.
        assert!(check_saved("Title\n=======\n\nBody, edited.\n", original).is_ok());
        // A leftover separator (one more than the description had) is refused.
        assert!(check_saved("Title\n=======\n\nBody\n=======\nmore\n", original).is_err());
        // So is a leftover opening marker, whatever the original had.
        assert!(check_saved("<<<<<<< a me (ours)\nTitle\n=======\n", original).is_err());
        assert!(check_saved("plain\n", "plain\n").is_ok());
    }

    #[test]
    fn a_text_without_a_final_line_feed() {
        let (t, overlap) = merge_with_markers("x", "y", "z", "a", "b").unwrap();
        assert!(overlap);
        assert_eq!(t, "<<<<<<< a\ny\n||||||| base\nx\n=======\nz\n>>>>>>> b\n");
    }
}
