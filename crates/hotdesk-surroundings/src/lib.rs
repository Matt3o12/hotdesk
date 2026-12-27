//! What an agent should know about the VM in which it runs.

use std::{fmt::Write, path::PathBuf};

/// Has to change together with what the VM can do, like the rest.
const START: &str = include_str!("start.md");
const REST: &str = include_str!("rest.md");

/// Added at the end, followed by a list of the folders.
const CACHES: &str = include_str!("caches.md");

/// A folder in the VM that is kept for later VMs, but that the host does not see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cache {
    pub path: PathBuf,
    /// Whether other projects can use it, too
    pub is_shared: bool,
}

/// `own` is a list in Markdown with what is only true for this agent, such as which of its files are copies.
pub fn text(own: &str, caches: &[Cache]) -> String {
    let mut text = [START, own, REST].concat();
    if !caches.is_empty() {
        text.push_str(CACHES);
        for cache in caches {
            let remark = if cache.is_shared {
                ". Other projects of the user share it and see what is in it"
            } else {
                ""
            };
            let _ = writeln!(text, "  - `{}`{remark}", cache.path.display());
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_learn_which_folders_are_caches() {
        let without = text("- Own\n", &[]);
        assert_eq!(without, format!("{START}- Own\n{REST}"));
        for part in [START, REST, CACHES] {
            assert!(part.ends_with('\n'));
        }
        let cache = |path: &str, is_shared| Cache {
            path: path.into(),
            is_shared,
        };
        let caches = [
            cache("/work/target", false),
            cache("/home/agent/.a b", true),
        ];
        let text = text("- Own\n", &caches);
        assert!(text.starts_with(&without));
        assert!(text.ends_with(
            "again.\n  - `/work/target`\n  - `/home/agent/.a b`. Other projects of the user share it and see what is in it\n"
        ));
    }
}
