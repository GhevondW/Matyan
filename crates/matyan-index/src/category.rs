//! Status categories (format.md section 9, config key `statuses`).

use std::collections::BTreeMap;
use std::fmt;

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

/// The map from status name to category, from the project's `statuses` setting.
///
/// A status that is not listed, and a ticket with no status at all, has category `todo`
/// (format.md section 9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusCategories {
    map: BTreeMap<String, Category>,
}

impl Default for StatusCategories {
    fn default() -> Self {
        Self::defaults()
    }
}

impl StatusCategories {
    /// The default statuses of format.md section 9: `todo`, `in_progress`, `blocked`, `review`,
    /// `done`, `cancelled`.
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
        StatusCategories { map }
    }

    /// From the value of the `statuses` config key: an array of `{"name", "category"}`.
    ///
    /// Entries without a string `name` are skipped; an unknown `category` counts as `todo`.
    /// A missing value, a value that is not an array, or an array with no usable entry gives
    /// the defaults.
    pub fn from_config(statuses: Option<&Value>) -> Self {
        let Some(items) = statuses.and_then(Value::as_array) else {
            return Self::defaults();
        };
        let map: BTreeMap<String, Category> = items
            .iter()
            .filter_map(|item| {
                let name = item.get("name")?.as_str()?;
                let category = item
                    .get("category")
                    .and_then(Value::as_str)
                    .and_then(Category::parse)
                    .unwrap_or(Category::Todo);
                Some((name.to_string(), category))
            })
            .collect();
        if map.is_empty() {
            Self::defaults()
        } else {
            StatusCategories { map }
        }
    }

    /// The category of a status; `todo` for an unknown or absent status.
    pub fn category(&self, status: Option<&str>) -> Category {
        status
            .and_then(|s| self.map.get(s))
            .copied()
            .unwrap_or(Category::Todo)
    }

    /// The listed statuses of one category.
    pub fn statuses(&self, category: Category) -> impl Iterator<Item = &str> {
        self.map
            .iter()
            .filter(move |(_, c)| **c == category)
            .map(|(s, _)| s.as_str())
    }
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
            {"name": "odd", "category": "nonsense"},
            {"category": "done"}
        ])));
        assert_eq!(c.category(Some("shipped")), Category::Done);
        assert_eq!(c.category(Some("odd")), Category::Todo);
        assert_eq!(
            c.category(Some("done")),
            Category::Todo,
            "not listed any more"
        );
        assert_eq!(
            StatusCategories::from_config(Some(&json!("x"))),
            StatusCategories::defaults()
        );
        assert_eq!(
            StatusCategories::from_config(Some(&json!([]))),
            StatusCategories::defaults()
        );
    }
}
