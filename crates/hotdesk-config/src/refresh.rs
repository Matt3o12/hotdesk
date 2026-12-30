use std::fmt;

use serde::Deserialize;

/// What happens if the files that define a dev shell have changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Refresh {
    /// It is prepared again before the session starts.
    Auto,
    /// The session uses an earlier one, until the user asks for a new one.
    Manual,
}

/// As in a file
impl fmt::Display for Refresh {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(match self {
            Self::Auto => "auto",
            Self::Manual => "manual",
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::Layer;

    #[test]
    fn there_are_two_ways() {
        for text in ["auto", "manual"] {
            let layer = Layer::parse(&format!("dev-shell-refresh = \"{text}\"")).unwrap();
            assert_eq!(layer.dev_shell_refresh.unwrap().to_string(), text);
        }
        for wrong in ["\"never\"", "\"Auto\"", "true"] {
            assert!(Layer::parse(&format!("dev-shell-refresh = {wrong}")).is_err());
        }
    }
}
