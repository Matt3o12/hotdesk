//! What an agent should know about the VM in which it runs.

use std::{fmt::Write, path::PathBuf};

use hotdesk_state_files::Kept;

/// Has to change together with what the VM can do, like the rest.
const START: &str = include_str!("start.md");
/// Which changes last depends on where the state of the agent is.
const WITH_USER: &str = include_str!("kept-with-user.md");
const FOR_VMS: &str = include_str!("kept-for-vms.md");
const LOST: &str = include_str!("lost.md");
/// For the list of the agent, if [`hotdesk_state_files::hide`] hides its instructions
pub const REPLACED: &str = include_str!("replaced.md");
const SYSTEM: &str = include_str!("system.md");
/// Computers with `x86_64` need no translation for its programs. A VM has the same architecture as its host.
const ROSETTA: &str = if cfg!(target_arch = "x86_64") {
    ""
} else {
    include_str!("rosetta.md")
};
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

/// Comes before the user's instructions.
const INSTRUCTIONS: &str = "\n# Instructions of the user for all projects\n\n";

/// `own` is a list in Markdown with what is only true for this agent, such as which of its files are copies.
/// `instructions` are those of the user, if the agent does not find them itself.
pub fn text(own: &str, kept: Kept, caches: &[Cache], instructions: Option<&str>) -> String {
    let kept = match kept {
        Kept::WithUser => WITH_USER,
        Kept::ForVms(_) => FOR_VMS,
        Kept::Lost => LOST,
    };
    let mut text = [START, kept, own, SYSTEM, ROSETTA, REST].concat();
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
    if let Some(instructions) = instructions.filter(|text| !text.trim().is_empty()) {
        text.push_str(INSTRUCTIONS);
        text.push_str(instructions);
        if !instructions.ends_with('\n') {
            text.push('\n');
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_learn_which_folders_are_caches() {
        let without = text("- Own\n", Kept::WithUser, &[], None);
        assert_eq!(
            without,
            format!("{START}{WITH_USER}- Own\n{SYSTEM}{ROSETTA}{REST}")
        );
        for part in [START, WITH_USER, FOR_VMS, LOST, SYSTEM, REST, CACHES] {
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
        let text = text("- Own\n", Kept::WithUser, &caches, None);
        assert!(text.starts_with(&without));
        assert!(text.ends_with(
            "again.\n  - `/work/target`\n  - `/home/agent/.a b`. Other projects of the user share it and see what is in it\n"
        ));
    }

    #[test]
    fn the_instructions_of_the_user_come_last() {
        let without = text("", Kept::Lost, &[], None);
        assert!(without.contains("including this conversation"));
        assert_eq!(text("", Kept::Lost, &[], Some(" \n")), without);
        let with = text("", Kept::Lost, &[], Some("Be brief"));
        assert_eq!(with, format!("{without}{INSTRUCTIONS}Be brief\n"));
    }
}
