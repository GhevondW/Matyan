//! Reads `docs/spec/mcp.md`: the exact examples (marked `<!-- tok:name -->`), their stated
//! sizes, the `instructions` text and the token-budget table.

#![allow(dead_code)]

use std::collections::BTreeMap;

pub fn mcp_md() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/spec/mcp.md");
    std::fs::read_to_string(path).expect("docs/spec/mcp.md")
}

/// One exact example response.
#[derive(Debug, Clone)]
pub struct Example {
    pub name: String,
    pub text: String,
    /// The size the spec states for it, in characters and estimated tokens.
    pub chars: usize,
    pub tokens: usize,
}

/// The number before `chars, ~<n> tokens` in `line`, and that token count.
fn stated_size(line: &str) -> Option<(usize, usize)> {
    let i = line.rfind(" chars, ~")?;
    let before = &line[..i];
    let start = before
        .rfind(|c: char| !(c.is_ascii_digit() || c == ','))
        .map_or(0, |p| p + 1);
    let chars: usize = before[start..].replace(',', "").parse().ok()?;
    let after = &line[i + " chars, ~".len()..];
    let end = after.find(|c: char| !c.is_ascii_digit())?;
    let tokens: usize = after[..end].parse().ok()?;
    Some((chars, tokens))
}

/// Every example marked `<!-- tok:name -->`, in document order.
pub fn examples() -> Vec<Example> {
    let doc = mcp_md();
    let lines: Vec<&str> = doc.lines().collect();
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        let Some(name) = line
            .strip_prefix("<!-- tok:")
            .and_then(|r| r.strip_suffix(" -->"))
        else {
            continue;
        };
        assert_eq!(
            lines[i + 1],
            "```text",
            "example {name} starts with ```text"
        );
        let body: Vec<&str> = lines[i + 2..]
            .iter()
            .take_while(|l| **l != "```")
            .copied()
            .collect();
        let (chars, tokens) = lines[..i]
            .iter()
            .rev()
            .take(3)
            .find_map(|l| stated_size(l))
            .unwrap_or_else(|| panic!("no stated size before example {name}"));
        out.push(Example {
            name: name.to_string(),
            text: body.join("\n"),
            chars,
            tokens,
        });
    }
    out
}

pub fn example(name: &str) -> Example {
    examples()
        .into_iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("no example {name} in mcp.md"))
}

/// The `instructions` text block of section 8.
pub fn instructions() -> String {
    let doc = mcp_md();
    let start = doc.find("## 8. Instructions").expect("section 8");
    let rest = &doc[start..];
    let open = rest.find("```text\n").expect("text block") + "```text\n".len();
    let close = rest[open..].find("\n```").expect("end of block");
    rest[open..open + close].to_string()
}

/// A row of the token-budget table (section 9).
#[derive(Debug, Clone)]
pub struct BudgetRow {
    pub label: String,
    pub example: usize,
    pub budget: usize,
    /// The budget cell as written, for rows with a rule ("+ context", "per notice").
    pub budget_text: String,
    pub cap: usize,
    pub cap_text: String,
}

fn leading_number(cell: &str) -> usize {
    let digits: String = cell
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == ',')
        .filter(|c| *c != ',')
        .collect();
    digits
        .parse()
        .unwrap_or_else(|_| panic!("no number in {cell:?}"))
}

/// The rows of the token-budget table, by their first cell.
pub fn budgets() -> BTreeMap<String, BudgetRow> {
    let doc = mcp_md();
    let start = doc.find("## 9. Token budgets").expect("section 9");
    let mut rows = BTreeMap::new();
    for line in doc[start..]
        .lines()
        .skip_while(|l| !l.starts_with("| Tool"))
        .skip(2)
    {
        if !line.starts_with('|') {
            break;
        }
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        let row = BudgetRow {
            label: cells[0].to_string(),
            example: leading_number(cells[1]),
            budget: leading_number(cells[2]),
            budget_text: cells[2].to_string(),
            cap: leading_number(cells[3]),
            cap_text: cells[3].to_string(),
        };
        rows.insert(row.label.clone(), row);
    }
    rows
}

/// The budget-table row of an example.
pub fn budget_label(example: &str) -> &'static str {
    match example {
        "stale" => "`E_STALE` (error + G-block)",
        "next" => "`next` (list of 3)",
        "next_claim" => "`next` with `claim`",
        "get" => "`get` (ticket)",
        "get_conflict" => "`get` (conflict)",
        "search" => "`search` (3 results)",
        "claim" => "`claim`",
        "error" => "an error",
        "release" => "`release`",
        "create" => "`create`",
        "update" | "update_desc" => "`update`",
        "comment" => "`comment`",
        "handoff" => "`handoff`",
        "resume" => "`resume`",
        "ask_human" => "`ask_human`",
        "sync" => "`sync`",
        "notices" => "notices",
        other => panic!("no budget row for example {other}"),
    }
}

/// Tokens as the spec estimates them: characters / 4, rounded up.
pub fn tokens(text: &str) -> usize {
    text.chars().count().div_ceil(4)
}
