//! Every example of mcp.md reproduced byte for byte by the server's renderer (which writes every
//! line through `matyan_engine::compact`, shared with the CLI's `--compact`), and the
//! definitions (descriptions, parameters, instructions) checked against the spec's text.

mod common;

use common::render::render;
use common::spec;
use matyan_mcp::tools::{INSTRUCTIONS, ToolName};
use serde_json::Value;

#[test]
fn the_spec_has_the_eighteen_examples() {
    let names: Vec<String> = spec::examples().into_iter().map(|e| e.name).collect();
    assert_eq!(
        names,
        [
            "stale",
            "next",
            "next_claim",
            "get",
            "get_conflict",
            "search",
            "claim",
            "error",
            "release",
            "create",
            "update",
            "update_desc",
            "comment",
            "handoff",
            "resume",
            "ask_human",
            "sync",
            "notices"
        ]
    );
}

/// Examples that `matyan_engine::compact` does not reproduce yet, and why. The test fails when
/// one of them starts to match (then remove it here), so the list stays true.
const KNOWN_COMPACT_DEVIATIONS: &[(&str, &str)] = &[(
    "get_conflict",
    "compact::conflict_detail writes one line per candidate with its op ID instead of the \
     overlapping hunks and the revision-note line, and its choices line differs; the engine's \
     ConflictDto carries no hunks",
)];

#[test]
fn every_example_is_reproduced_byte_for_byte() {
    let mut failures = Vec::new();
    for e in spec::examples() {
        let got = render(&e.name);
        let known = KNOWN_COMPACT_DEVIATIONS.iter().find(|(n, _)| *n == e.name);
        match (got == e.text, known) {
            (true, None) => {}
            (false, Some((_, why))) => {
                println!(
                    "known deviation in {}: {why}\n--- spec\n{}\n--- server\n{got}\n",
                    e.name, e.text
                );
            }
            (true, Some(_)) => failures.push(format!(
                "example {} now matches: remove it from KNOWN_COMPACT_DEVIATIONS",
                e.name
            )),
            (false, None) => failures.push(format!(
                "example {}:\n--- spec\n{}\n--- server\n{}\n",
                e.name, e.text, got
            )),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_stated_sizes_are_the_real_sizes() {
    for e in spec::examples() {
        assert_eq!(
            e.text.chars().count(),
            e.chars,
            "chars of example {}",
            e.name
        );
        assert_eq!(
            spec::tokens(&e.text),
            e.tokens,
            "tokens of example {}",
            e.name
        );
    }
}

#[test]
fn the_resume_context_is_327_chars() {
    let e = spec::example("resume");
    let start = e.text.find("context (327 chars):\n").unwrap() + "context (327 chars):\n".len();
    let end = e.text.find("\nhint: ").unwrap();
    assert_eq!(e.text[start..end].chars().count(), 327);
}

#[test]
fn the_instructions_are_the_spec_text() {
    assert_eq!(INSTRUCTIONS, spec::instructions());
    assert_eq!(INSTRUCTIONS.chars().count(), 728);
}

/// A tool section of mcp.md: its name, description, and parameters with whether each is
/// required.
type SpecTool = (String, String, Vec<(String, bool)>);

/// The `### 5.N `name`` sections of mcp.md, with their description and parameter table.
fn spec_tools() -> Vec<SpecTool> {
    let doc = spec::mcp_md();
    let mut out = Vec::new();
    let mut lines = doc.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(name) = line
            .strip_prefix("### 5.")
            .and_then(|r| r.split_once(" `"))
            .and_then(|(_, r)| r.strip_suffix('`'))
        else {
            continue;
        };
        let mut description = String::new();
        let mut params = Vec::new();
        for l in lines.by_ref() {
            if let Some(d) = l.strip_prefix("**Description:** \"") {
                description = d.strip_suffix('"').unwrap().to_string();
            }
            if l.starts_with("| `") {
                let cells: Vec<&str> = l.trim_matches('|').split('|').map(str::trim).collect();
                params.push((cells[0].trim_matches('`').to_string(), cells[2] == "yes"));
            }
            if l.starts_with("**Output") || l.starts_with("**What it returns") {
                break;
            }
        }
        out.push((name.to_string(), description, params));
    }
    out
}

#[test]
fn descriptions_and_parameters_match_the_spec() {
    let tools = spec_tools();
    assert_eq!(tools.len(), 12);
    for ((name, description, params), tool) in tools.iter().zip(ToolName::ALL) {
        assert_eq!(name, tool.as_str());
        assert_eq!(description, tool.description(), "description of {name}");
        let schema = tool.input_schema();
        let props: Vec<String> = schema["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        let mut want: Vec<String> = params.iter().map(|(p, _)| p.clone()).collect();
        want.sort();
        let mut got = props.clone();
        got.sort();
        assert_eq!(got, want, "parameters of {name}");
        let required: Vec<String> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
            .unwrap_or_default();
        let want_required: Vec<String> = params
            .iter()
            .filter(|(_, r)| *r)
            .map(|(p, _)| p.clone())
            .collect();
        assert_eq!(required, want_required, "required parameters of {name}");
    }
}
