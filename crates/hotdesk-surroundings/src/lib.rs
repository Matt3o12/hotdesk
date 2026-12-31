//! What an agent should know about the VM in which it runs.

use std::{fmt::Write, path::PathBuf};

use hotdesk_state_files::Kept;

/// Has to change together with what the VM can do, like the rest.
const START: &str = include_str!("start.md");
/// Which changes last depends on where the state of the agent is.
const WITH_USER: &str = include_str!("kept-with-user.md");
const FOR_VMS: &str = include_str!("kept-for-vms.md");
const LOST: &str = include_str!("lost.md");
/// If [`hotdesk_state_files::hide`] hides the user's instructions
const REPLACED: &str = include_str!("replaced.md");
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

/// Lists in Markdown with what is only true for one agent, such as which of its files are copies
#[derive(Debug)]
pub struct OwnFiles {
    /// If the agent has the same state as on the host
    pub with_user: &'static str,
    /// If only VMs use the state
    pub for_vms: &'static str,
}

/// `is_replaced` is whether the user has chosen other instructions for VMs.
pub fn text(own: &OwnFiles, kept: Kept, is_replaced: bool, caches: &[Cache]) -> String {
    let (kept, own, replaced) = match kept {
        Kept::WithUser if is_replaced => (WITH_USER, own.with_user, REPLACED),
        Kept::WithUser => (WITH_USER, own.with_user, ""),
        // The agent gets a copy of the instructions in any case.
        Kept::ForVms(_) => (FOR_VMS, own.for_vms, ""),
        Kept::Lost => (LOST, own.for_vms, ""),
    };
    let mut text = [START, kept, own, replaced, SYSTEM, ROSETTA, REST].concat();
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

/// The instructions of the user as the end of that text, for an agent that does not find them itself
pub fn instructions(text: &str) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    let end = if text.ends_with('\n') { "" } else { "\n" };
    [INSTRUCTIONS, text, end].concat()
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: OwnFiles = OwnFiles {
        with_user: "- With the user\n",
        for_vms: "- For VMs\n",
    };

    #[test]
    fn the_text_depends_on_where_the_state_is() {
        for (kept, is_replaced, expected) in [
            (Kept::WithUser, false, [WITH_USER, OWN.with_user, ""]),
            (Kept::WithUser, true, [WITH_USER, OWN.with_user, REPLACED]),
            (
                Kept::ForVms("/a".as_ref()),
                true,
                [FOR_VMS, OWN.for_vms, ""],
            ),
            (Kept::Lost, true, [LOST, OWN.for_vms, ""]),
        ] {
            let expected = expected.concat();
            assert_eq!(
                text(&OWN, kept, is_replaced, &[]),
                format!("{START}{expected}{SYSTEM}{ROSETTA}{REST}")
            );
        }
        for part in [
            START, WITH_USER, FOR_VMS, LOST, REPLACED, SYSTEM, REST, CACHES,
        ] {
            assert!(part.ends_with('\n'));
        }
    }

    #[test]
    fn agents_learn_which_folders_are_caches() {
        let without = text(&OWN, Kept::WithUser, false, &[]);
        let cache = |path: &str, is_shared| Cache {
            path: path.into(),
            is_shared,
        };
        let caches = [
            cache("/work/target", false),
            cache("/home/agent/.a b", true),
        ];
        let text = text(&OWN, Kept::WithUser, false, &caches);
        assert!(text.starts_with(&without));
        assert!(text.ends_with(
            "again.\n  - `/work/target`\n  - `/home/agent/.a b`. Other projects of the user share it and see what is in it\n"
        ));
    }

    #[test]
    fn instructions_have_a_title_and_an_end() {
        assert_eq!(instructions(" \n"), "");
        for text in ["Be brief", "Be brief\n"] {
            assert_eq!(instructions(text), format!("{INSTRUCTIONS}Be brief\n"));
        }
    }
}
