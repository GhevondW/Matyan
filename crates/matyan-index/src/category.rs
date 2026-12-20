//! Status categories (format.md section 9, config key `statuses`).

use std::collections::BTreeMap;
use std::fmt;

use matyan_core::ids;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The category of a status. `next` takes `todo` tickets whose dependencies are `done` (or
/// deleted); the inbox lists `review` tickets; the TUI board has a column per category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Todo,
    Active,
    Blocked,
    Review,
    Done,
    Cancelled,
}

impl Category {
    /// Every category, in board order.
    pub const ALL: [Category; 6] = [
        Category::Todo,
        Category::Active,
        Category::Blocked,
        Category::Review,
        Category::Done,
        Category::Cancelled,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Category::Todo => "todo",
            Category::Active => "active",
            Category::Blocked => "blocked",
            Category::Review => "review",
            Category::Done => "done",
            Category::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

impl fmt::Display for Category {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The map from status name to category, from the project's `statuses` and `default_status`
/// settings, read the way `matyan_core::query::Settings::from_project` reads them.
///
/// A status that is not listed has category `todo`; a ticket whose `status` was never set has
/// the status `default_status` (format.md section 9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusCategories {
    map: BTreeMap<String, Category>,
    /// The status of a ticket whose `status` was never set.
    default_status: String,
}

/// The default of the `default_status` setting (format.md section 9).
pub const DEFAULT_STATUS: &str = "todo";

impl Default for StatusCategories {
    fn default() -> Self {
        Self::defaults()
    }
}

impl StatusCategories {
    /// The default statuses of format.md section 9: `todo`, `in_progress`, `blocked`, `review`,
    /// `done`, `cancelled`; `default_status` is `todo`.
    pub fn defaults() -> Self {
        let map = [
            ("todo", Category::Todo),
            ("in_progress", Category::Active),
            ("blocked", Category::Blocked),
            ("review", Category::Review),
            ("done", Category::Done),
            ("cancelled", Category::Cancelled),
        ]
        .into_iter()
        .map(|(s, c)| (s.to_string(), c))
        .collect();
        StatusCategories {
            map,
            default_status: DEFAULT_STATUS.to_string(),
        }
    }

    /// From the value of the `statuses` config key, with the default `default_status`. See
    /// [`StatusCategories::from_settings`].
    pub fn from_config(statuses: Option<&Value>) -> Self {
        Self::from_settings(statuses, None)
    }

    /// From the values of the `statuses` and `default_status` config keys.
    ///
    /// `statuses` is an array of `{"name", "category"}` and is used as given, so an empty array
    /// gives category `todo` to every status. A missing or `null` value, or one of the wrong
    /// shape (an entry whose `name` is not a name or whose `category` is unknown; validation
    /// rules these out), gives the defaults. A missing, `null` or non-string `default_status`
    /// is `todo`.
    pub fn from_settings(statuses: Option<&Value>, default_status: Option<&Value>) -> Self {
        let mut out = Self::defaults();
        if let Some(map) = statuses.filter(|v| !v.is_null()).and_then(parse_statuses) {
            out.map = map;
        }
        if let Some(s) = default_status
            .filter(|v| !v.is_null())
            .and_then(Value::as_str)
        {
            out.default_status = s.to_string();
        }
        out
    }

    /// The category of a status; `None` (never set) means `default_status`. A status that is not
    /// listed is `todo`.
    pub fn category(&self, status: Option<&str>) -> Category {
        let status = status.unwrap_or(&self.default_status);
        self.map.get(status).copied().unwrap_or(Category::Todo)
    }

    /// The status of a ticket whose `status` was never set.
    pub fn default_status(&self) -> &str {
        &self.default_status
    }

    /// The listed statuses of one category.
    pub fn statuses(&self, category: Category) -> impl Iterator<Item = &str> {
        self.map
            .iter()
            .filter(move |(_, c)| **c == category)
            .map(|(s, _)| s.as_str())
    }
}

/// The `statuses` array, all or nothing, like core's settings: `None` if any entry is malformed.
/// For a repeated name the first entry wins (validation refuses repeats).
fn parse_statuses(v: &Value) -> Option<BTreeMap<String, Category>> {
    let mut map = BTreeMap::new();
    for item in v.as_array()? {
        let name = item.get("name")?.as_str().filter(|n| ids::is_name(n))?;
        let category = Category::parse(item.get("category")?.as_str()?)?;
        map.entry(name.to_string()).or_insert(category);
    }
    Some(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_and_unknown_statuses() {
        let c = StatusCategories::defaults();
        assert_eq!(c.category(Some("in_progress")), Category::Active);
        assert_eq!(c.category(Some("done")), Category::Done);
        assert_eq!(c.category(Some("whatever")), Category::Todo);
        assert_eq!(c.category(None), Category::Todo);
        assert_eq!(c.statuses(Category::Done).collect::<Vec<_>>(), ["done"]);
    }

    #[test]
    fn from_config() {
        let c = StatusCategories::from_config(Some(&json!([
            {"name": "open", "category": "todo"},
            {"name": "shipped", "category": "done"},
        ])));
        assert_eq!(c.category(Some("shipped")), Category::Done);
        assert_eq!(c.category(Some("open")), Category::Todo);
        assert_eq!(
            c.category(Some("done")),
            Category::Todo,
            "not listed any more"
        );
        // The wrong shape gives the defaults, as in core.
        for bad in [
            json!("x"),
            json!([{"name": "odd", "category": "nonsense"}]),
            json!([{"category": "done"}]),
        ] {
            assert_eq!(
                StatusCategories::from_config(Some(&bad)),
                StatusCategories::defaults(),
                "{bad}"
            );
        }
        assert_eq!(
            StatusCategories::from_config(Some(&Value::Null)),
            StatusCategories::defaults()
        );
        // An empty list is used as given: every status is `todo`.
        let empty = StatusCategories::from_config(Some(&json!([])));
        assert_eq!(empty.category(Some("done")), Category::Todo);
    }

    #[test]
    fn a_ticket_without_status_has_the_default_status() {
        let statuses = json!([
            {"name": "backlog", "category": "blocked"},
            {"name": "done", "category": "done"},
        ]);
        let c = StatusCategories::from_settings(Some(&statuses), Some(&json!("backlog")));
        assert_eq!(c.default_status(), "backlog");
        assert_eq!(c.category(None), Category::Blocked);
        assert_eq!(c.category(Some("done")), Category::Done);
        let c = StatusCategories::from_settings(Some(&statuses), Some(&Value::Null));
        assert_eq!(c.category(None), Category::Todo, "todo is not listed");
    }
}
