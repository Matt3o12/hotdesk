//! Which part of an agent's own settings another state starts with.

use serde_json::{Map, Value};

/// Longer than any choice from a list
const MAX_LENGTH: usize = 100;

/// Those with one of these names. Only simple values count: whatever an agent adds later, for example a login in an
/// object, does not get into another state.
pub fn preferences(all: &Map<String, Value>, names: &[&str]) -> Map<String, Value> {
    let is_simple = |value: &Value| match value {
        Value::Bool(_) | Value::Number(_) => true,
        Value::String(text) => text.len() <= MAX_LENGTH,
        _ => false,
    };
    let kept = all
        .iter()
        .filter(|(name, value)| names.contains(&name.as_str()) && is_simple(value));
    kept.map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}
