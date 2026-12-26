//! The six TUI views and their live snapshot counts.

use serde_json::Value;

/// One main view in the TUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Conversation,
    Repl,
    Context,
    Symbols,
    Subagents,
    DebugRaw,
}

impl Default for Tab {
    fn default() -> Self {
        Self::Conversation
    }
}

impl Tab {
    /// All views in navigation order.
    pub const ALL: [Tab; 6] = [
        Tab::Conversation,
        Tab::Repl,
        Tab::Context,
        Tab::Symbols,
        Tab::Subagents,
        Tab::DebugRaw,
    ];

    /// Zero-based position in the tab strip.
    #[must_use]
    pub fn index(self) -> usize {
        match self {
            Tab::Conversation => 0,
            Tab::Repl => 1,
            Tab::Context => 2,
            Tab::Symbols => 3,
            Tab::Subagents => 4,
            Tab::DebugRaw => 5,
        }
    }

    /// Resolve a 1-based Alt shortcut index.
    #[must_use]
    pub fn from_number(number: usize) -> Option<Self> {
        number
            .checked_sub(1)
            .and_then(|index| Self::ALL.get(index).copied())
    }

    /// Stable label in the tab strip and palette.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Tab::Conversation => "Conversation",
            Tab::Repl => "Terminals",
            Tab::Context => "Context",
            Tab::Symbols => "Symbols",
            Tab::Subagents => "Subagents",
            Tab::DebugRaw => "Debug raw",
        }
    }

    /// Uppercase label for instrument-style headers.
    #[must_use]
    pub fn upper(self) -> &'static str {
        match self {
            Tab::Conversation => "CONVERSATION",
            Tab::Repl => "TERMINALS",
            Tab::Context => "CONTEXT",
            Tab::Symbols => "SYMBOLS",
            Tab::Subagents => "SUBAGENTS",
            Tab::DebugRaw => "DEBUG RAW",
        }
    }

    /// Resolve a palette or command name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        let normal = name.to_ascii_lowercase().replace(['_', '-', ' '], "");
        if normal == "repl" || normal == "terminals" {
            return Some(Tab::Repl);
        }
        if normal == "instructions" {
            return Some(Tab::Context);
        }
        Self::ALL.into_iter().find(|tab| {
            let label = tab
                .label()
                .to_ascii_lowercase()
                .replace(['_', '-', ' '], "");
            normal == label
        })
    }

    /// Next view wrapping at the end.
    #[must_use]
    pub fn next(self) -> Self {
        Self::ALL[(self.index() + 1) % Self::ALL.len()]
    }

    /// Previous view wrapping at the start.
    #[must_use]
    pub fn previous(self) -> Self {
        Self::ALL[(self.index() + Self::ALL.len() - 1) % Self::ALL.len()]
    }

    /// Live count shown next to the label; `None` hides the counter.
    #[must_use]
    pub fn count(self, snapshot: &Value) -> Option<usize> {
        let count = match self {
            Tab::Conversation | Tab::DebugRaw => return None,
            Tab::Repl => {
                if let Some(terminals) = snapshot.get("terminals").and_then(Value::as_array)
                    && !terminals.is_empty()
                {
                    terminals.len()
                } else {
                    snapshot
                        .get("repl")
                        .and_then(|repl| repl.get("count"))
                        .and_then(Value::as_u64)
                        .map(|value| value as usize)
                        .or_else(|| {
                            snapshot
                                .get("transcript")
                                .and_then(Value::as_array)
                                .map(|blocks| {
                                    blocks
                                        .iter()
                                        .filter(|block| {
                                            block.get("type").and_then(Value::as_str)
                                                == Some("cell")
                                        })
                                        .count()
                                })
                        })
                        .unwrap_or(0)
                }
            }
            Tab::Context => snapshot
                .get("context")
                .and_then(|context| context.get("rounds"))
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0),
            Tab::Symbols => array_len(snapshot, "symbols"),
            Tab::Subagents => array_len(snapshot, "subagents"),
        };
        (count > 0).then_some(count)
    }
}

fn array_len(snapshot: &Value, key: &str) -> usize {
    snapshot
        .get(key)
        .and_then(Value::as_array)
        .map_or(0, Vec::len)
}

#[cfg(test)]
mod tests {
    use super::Tab;
    use serde_json::json;

    #[test]
    fn tabs_round_trip_and_count_from_snapshot() {
        assert_eq!(Tab::ALL.len(), 6);
        assert_eq!(Tab::from_number(1), Some(Tab::Conversation));
        assert_eq!(Tab::from_number(4), Some(Tab::Symbols));
        assert_eq!(Tab::from_number(7), None);
        assert_eq!(Tab::from_name("instructions"), Some(Tab::Context));
        assert_eq!(Tab::Conversation.next(), Tab::Repl);
        assert_eq!(Tab::Conversation.previous(), Tab::DebugRaw);
        assert_eq!(Tab::from_name("debug raw"), Some(Tab::DebugRaw));
        let snapshot = json!({
            "transcript": [{"type": "cell"}, {"type": "cell"}],
            "context": {"rounds": [{}, {}]},
            "instructions": [{}, {}, {}, {}, {}],
            "symbols": [{}, {}, {}, {}],
            "subagents": [{}]
        });
        assert_eq!(Tab::Repl.count(&snapshot), Some(2));
        assert_eq!(Tab::Context.count(&snapshot), Some(2));
        assert_eq!(Tab::Symbols.count(&snapshot), Some(4));
        assert_eq!(Tab::Subagents.count(&snapshot), Some(1));
        assert_eq!(Tab::DebugRaw.count(&snapshot), None);
        assert_eq!(Tab::Symbols.count(&json!({})), None);
    }
}
