//! What changed between two states of a ticket, in the item forms of the `changed` notice
//! (mcp.md section 4.5): `status in_progress->blocked`, `title`, `description`,
//! `labels +x -y`, `comment "first 80 chars"`.

use std::collections::BTreeSet;

use matyan_core::TicketState;
use serde_json::Value;

/// A value in an item: strings bare (JSON-quoted if empty or with a space), `null` for absent.
pub fn item_value(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "null".into(),
        Some(Value::String(s)) if s.is_empty() || s.contains(char::is_whitespace) => {
            serde_json::to_string(s).unwrap_or_default()
        }
        Some(Value::String(s)) => s.clone(),
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// The first `n` characters of a note body on one line, JSON-quoted.
pub fn note_excerpt(body: &str, n: usize) -> String {
    let one: String = body
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .take(n)
        .collect();
    serde_json::to_string(&one).unwrap_or_default()
}

/// `labels +x -y` for one set field, or `None` if it didn't change.
pub fn set_item(field: &str, added: &[&str], removed: &[&str]) -> Option<String> {
    if added.is_empty() && removed.is_empty() {
        return None;
    }
    let mut parts = vec![field.to_string()];
    parts.extend(added.iter().map(|a| format!("+{a}")));
    parts.extend(removed.iter().map(|r| format!("-{r}")));
    Some(parts.join(" "))
}

/// The items that take `before` to `after`.
pub fn diff_items(before: &TicketState, after: &TicketState) -> Vec<String> {
    let mut items = Vec::new();
    for f in ["status", "priority", "assignee", "type", "deleted"] {
        let (b, a) = (before.field(f), after.field(f));
        if b != a {
            items.push(format!("{f} {}->{}", item_value(b), item_value(a)));
        }
    }
    if before.field("title") != after.field("title") {
        items.push("title".into());
    }
    if before.description.text != after.description.text {
        items.push("description".into());
    }
    let fields: BTreeSet<&String> = before.sets.keys().chain(after.sets.keys()).collect();
    for f in fields {
        let b: BTreeSet<&str> = before.set(f).collect();
        let a: BTreeSet<&str> = after.set(f).collect();
        let added: Vec<&str> = a.difference(&b).copied().collect();
        let removed: Vec<&str> = b.difference(&a).copied().collect();
        if let Some(i) = set_item(f, &added, &removed) {
            items.push(i);
        }
    }
    let extra: BTreeSet<&String> = before
        .fields
        .keys()
        .chain(after.fields.keys())
        .filter(|k| !crate::read::KNOWN_FIELDS.contains(&k.as_str()))
        .collect();
    // An extra field's value can be any JSON: cut at 60 characters, as C-lines cut field values
    // (mcp.md 4.3), so a `changed` notice stays one short line.
    let cut = |s: String| {
        if s.chars().count() <= 60 {
            s
        } else {
            format!("{}...", s.chars().take(60).collect::<String>())
        }
    };
    for f in extra {
        let (b, a) = (before.field(f), after.field(f));
        if b != a {
            items.push(format!(
                "{f} {}->{}",
                cut(item_value(b)),
                cut(item_value(a))
            ));
        }
    }
    let old: BTreeSet<&str> = before.notes.iter().map(|n| n.id.as_str()).collect();
    for n in &after.notes {
        if n.kind != "revision" && !old.contains(n.id.as_str()) {
            items.push(format!("{} {}", n.kind, note_excerpt(&n.body, 80)));
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use matyan_core::state::FieldValue;
    use matyan_core::{Hlc, TicketId};

    #[test]
    fn long_extra_field_values_are_cut() {
        let before = TicketState::new(TicketId::parse("mt-7f3k9").unwrap());
        let mut after = before.clone();
        let long = "x".repeat(500);
        after.fields.insert(
            "import".into(),
            FieldValue {
                value: serde_json::json!({ "source": long }),
                op: "3f9a0c2e1b7d4a6f8e5c9b0a1d2e3f40/0".parse().unwrap(),
                hlc: Hlc::new(1, 0),
                actor: "laptop/alice".into(),
            },
        );
        let items = diff_items(&before, &after);
        assert_eq!(items.len(), 1, "{items:?}");
        let expected: String = serde_json::to_string(&serde_json::json!({ "source": long }))
            .unwrap()
            .chars()
            .take(60)
            .collect();
        assert_eq!(items[0], format!("import null->{expected}..."));
    }
}
