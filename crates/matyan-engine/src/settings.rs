//! Project settings: the well-known `config` keys of format.md section 9. The effective values
//! come from `matyan_core::query::Settings`; this module adds the shape checks that writers
//! run before a `config` op, and helpers for messages and `matyan config`.

use matyan_core::ids;
pub use matyan_core::query::{Category, DEFAULT_LEASE_S, Settings as ProjectSettings, StatusDef};
use serde_json::{Value, json};

/// The well-known config keys (format.md section 9).
pub const WELL_KNOWN_KEYS: [&str; 6] = [
    "statuses",
    "default_status",
    "human_only",
    "lease_s",
    "sync_before_claim",
    "context",
];

/// The category of a status, or of `default_status` for a ticket with no status.
pub fn category(s: &ProjectSettings, status: Option<&str>) -> Category {
    s.category(status.unwrap_or(&s.default_status))
}

/// The first status of a category (mcp.md section 3.3), falling back to the default name of
/// that category when the project has none.
pub fn first_of(s: &ProjectSettings, category: Category) -> String {
    s.first_status_in(category)
        .map(str::to_string)
        .unwrap_or_else(|| {
            match category {
                Category::Todo => "todo",
                Category::Active => "in_progress",
                Category::Blocked => "blocked",
                Category::Review => "review",
                Category::Done => "done",
                Category::Cancelled => "cancelled",
            }
            .to_string()
        })
}

/// The status names, comma-separated, for messages.
pub fn status_names(s: &ProjectSettings) -> String {
    s.statuses
        .iter()
        .map(|s| s.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The effective value of a well-known key, as JSON (`None` for an unknown key, and for
/// `context` when it is not set).
pub fn value_of(s: &ProjectSettings, key: &str) -> Option<Value> {
    match key {
        "statuses" => Some(json!(
            s.statuses
                .iter()
                .map(|d| json!({"name": d.name, "category": d.category.as_str()}))
                .collect::<Vec<_>>()
        )),
        "default_status" => Some(json!(s.default_status)),
        "human_only" => Some(json!(s.human_only)),
        "lease_s" => Some(json!(s.lease_s)),
        "sync_before_claim" => Some(json!(s.sync_before_claim)),
        "context" => s.context.as_ref().map(|c| json!(c)),
        _ => None,
    }
}

/// The default value of a well-known key.
pub fn default_value(key: &str) -> Option<Value> {
    value_of(&ProjectSettings::default(), key)
}

/// Checks the shape of a well-known key's value (format.md sections 7 and 9). `null` is always
/// allowed (it means the default). Other keys accept any value.
pub fn check_value(key: &str, value: &Value) -> Result<(), String> {
    if value.is_null() {
        return Ok(());
    }
    match key {
        "statuses" => {
            let items = value
                .as_array()
                .ok_or("statuses must be an array of {\"name\", \"category\"}")?;
            if items.is_empty() {
                return Err("statuses must list at least one status".into());
            }
            let mut names = Vec::new();
            for item in items {
                let obj = item
                    .as_object()
                    .ok_or("each status must be an object {\"name\", \"category\"}")?;
                let name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|n| ids::is_name(n))
                    .ok_or("each status needs a `name` that is a name (^[a-z][a-z0-9_]{0,31}$)")?;
                let cat = obj.get("category").and_then(Value::as_str).unwrap_or("");
                if cat.parse::<Category>().is_err() {
                    return Err(format!(
                        "status {name}: `category` must be todo, active, blocked, review, done \
                         or cancelled"
                    ));
                }
                if names.contains(&name) {
                    return Err(format!("status {name} is listed twice"));
                }
                names.push(name);
            }
            Ok(())
        }
        "default_status" => match value.as_str() {
            Some(s) if ids::is_name(s) => Ok(()),
            _ => Err("default_status must be a status name".into()),
        },
        "human_only" => match value.as_array() {
            Some(items) if items.iter().all(|v| v.as_str().is_some_and(ids::is_name)) => Ok(()),
            _ => Err("human_only must be an array of status names".into()),
        },
        "lease_s" => match value.as_u64() {
            Some(n) if (60..=86_400).contains(&n) => Ok(()),
            _ => Err("lease_s must be an integer from 60 to 86400".into()),
        },
        "sync_before_claim" => match value {
            Value::Bool(_) => Ok(()),
            _ => Err("sync_before_claim must be true or false".into()),
        },
        "context" => match value {
            Value::String(_) => Ok(()),
            _ => Err("context must be a string".into()),
        },
        _ => Ok(()),
    }
}

/// The settings as they would be after writing `value` (shape-checked with [`check_value`])
/// for the well-known key `key`; `null` is the key's default. Other keys change nothing.
pub fn with_value(s: &ProjectSettings, key: &str, value: &Value) -> ProjectSettings {
    let d = ProjectSettings::default();
    let mut s = s.clone();
    match key {
        "statuses" => {
            s.statuses = value.as_array().map_or(d.statuses, |items| {
                items
                    .iter()
                    .filter_map(|i| {
                        Some(StatusDef {
                            name: i.get("name")?.as_str()?.to_string(),
                            category: i.get("category")?.as_str()?.parse().ok()?,
                        })
                    })
                    .collect()
            })
        }
        "default_status" => {
            s.default_status = value.as_str().map_or(d.default_status, str::to_string)
        }
        "human_only" => {
            s.human_only = value.as_array().map_or(d.human_only, |items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
        }
        "lease_s" => {
            s.lease_s = value
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(d.lease_s)
        }
        "sync_before_claim" => s.sync_before_claim = value.as_bool().unwrap_or(d.sync_before_claim),
        "context" => s.context = value.as_str().map(str::to_string),
        _ => {}
    }
    s
}

/// The names that `default_status` and `human_only` give but that are not statuses, as
/// `(key, message)`: the status part of the `config` check of `matyan doctor`.
pub fn status_problems(s: &ProjectSettings) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if !s.is_known_status(&s.default_status) {
        out.push((
            "default_status",
            format!("default_status {} is not a status", s.default_status),
        ));
    }
    for h in &s.human_only {
        if !s.is_known_status(h) {
            out.push((
                "human_only",
                format!("human_only names {h}, which is not a status"),
            ));
        }
    }
    out
}

/// The problems of the settings as a whole (the `config` check of `matyan doctor`): every
/// `human_only` name and `default_status` must be statuses; a context over 8,000 characters is
/// a warning. Returns `(failures, warnings)`.
pub fn check_settings(s: &ProjectSettings) -> (Vec<String>, Vec<String>) {
    let mut fail = Vec::new();
    let mut warn = Vec::new();
    if !s.is_known_status(&s.default_status) {
        fail.push(format!(
            "default_status {} is not a status ({})",
            s.default_status,
            status_names(s)
        ));
    }
    for h in &s.human_only {
        if !s.is_known_status(h) {
            fail.push(format!("human_only names {h}, which is not a status"));
        }
    }
    if !(60..=86_400).contains(&s.lease_s) {
        fail.push(format!("lease_s {} is not 60 to 86400", s.lease_s));
    }
    if let Some(c) = &s.context
        && c.chars().count() > 8000
    {
        warn.push(format!(
            "context has {} characters; agents read all of it at session start",
            c.chars().count()
        ));
    }
    (fail, warn)
}
