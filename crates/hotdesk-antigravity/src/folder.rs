//! Puts the folder together in which Antigravity finds its state.

use std::{
    collections::BTreeSet,
    ffi::OsString,
    fmt::Write,
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;
use hotdesk_rules::{Access, File, HOME, Link, Mount, Rule};
use hotdesk_state_files::{Copies, FromHost, Kept, Places, hide, read_plain, warn_about_links};
use hotdesk_surroundings::OwnFiles;

use crate::{
    CLI, FOLDER, FOLDERS, Host, INSTRUCTIONS, MOUNTED, NAME, Section, settings::MAX_SETTINGS,
};

/// Antigravity reads both from its state, as rules that always apply.
pub const RULES: [&str; 2] = ["AGENTS.md", "GEMINI.md"];

/// What is only true for Antigravity, as a part of what it should know about the VM
pub const OWN_FILES: OwnFiles = OwnFiles {
    with_user: include_str!("own-files.md"),
    for_vms: include_str!("own-files-of-vms.md"),
};

/// Where links are in the state. Everything else can be huge, and Antigravity itself fills it.
const LINKS: Places = Places {
    folders: &["", CLI, "config"],
    trees: &[
        "antigravity-cli/agents",
        "antigravity-cli/plugins",
        "antigravity-cli/rules",
        "antigravity-cli/skills",
        "antigravity-cli/themes",
        "antigravity-cli/workflows",
        "config/agents",
        "config/global_workflows",
        "config/plugins",
        "config/rules",
        "config/skills",
        "config/workflows",
        "plugins",
        "skills",
    ],
    skipped: &[],
};

/// Folders with what the user has written, for a VM with another state. Plugins belong to the state.
const TREES: &[&str] = &[
    "antigravity-cli/agents",
    "antigravity-cli/rules",
    "antigravity-cli/skills",
    "antigravity-cli/themes",
    "antigravity-cli/workflows",
    "config/agents",
    "config/global_workflows",
    "config/rules",
    "config/skills",
    "config/workflows",
    "skills",
];

/// The same for files, and what stands for none
const FILES: [(&str, &str); 2] = [
    ("antigravity-cli/keybindings.json", "[]"),
    ("config/hooks.json", "{}"),
];

/// What else Antigravity reads directly in its state
pub const READ: [&str; 4] = ["AGENTS.md", "GEMINI.md", "plugins", "skills"];

/// Antigravity ignores the rest of a longer file with rules.
pub const MAX_RULE: usize = 12_000;

/// An agent could create any number of files, and there is a link for each.
pub const MAX_ENTRIES: usize = 200;

/// Where the content of the state is in the VM. Without a state that is kept, nothing has to be apart from the rule for
/// the VM.
fn place(kept: Kept) -> PathBuf {
    let folder = if kept == Kept::Lost { FOLDER } else { MOUNTED };
    Path::new(HOME).join(folder)
}

/// Also for a link that leads to nothing
fn has(state: &Path, name: &str) -> bool {
    state.join(name).symlink_metadata().is_ok()
}

impl Section {
    /// Mounts the state, and puts the folder together in which Antigravity finds it.
    pub fn add_state(&mut self, host: &Host, state: &Path) -> Result<()> {
        let folder = Path::new(HOME).join(FOLDER);
        let place = place(host.kept);
        // Antigravity and the settings of the user can name files by their path on the host.
        let in_home = host.state.strip_prefix(host.home);
        let in_home = in_home.ok().map(|path| Path::new(HOME).join(path));
        for path in [Some(host.state.to_owned()), in_home].into_iter().flatten() {
            if path != folder {
                self.link(path, place.clone());
            }
        }
        let own = self.add_rules(host, state);
        if host.kept == Kept::Lost {
            return Ok(());
        }

        self.rules.push(Rule::Mount(Mount {
            source: state.to_owned(),
            target: place.clone(),
            access: Access::Writable,
        }));
        for name in self.entries(host, state) {
            if !own.iter().any(|own| name == *own) {
                self.link(folder.join(&name), place.join(&name));
            }
        }
        if host.kept == Kept::WithUser && host.instructions.is_some() {
            // The others are not linked.
            let names = INSTRUCTIONS.iter().copied();
            let names: Vec<_> = names.filter(|name| name.contains('/')).collect();
            let rules = hide(host.state, &place, false, &names, host.visible)?;
            self.rules.extend(rules);
        }
        Ok(())
    }

    /// Adds what Antigravity should know about the VM, and the user's instructions if they are not those in the state.
    /// Returns the names of the files in the state that this replaces.
    fn add_rules(&mut self, host: &Host, state: &Path) -> Vec<&'static str> {
        let folder = Path::new(HOME).join(FOLDER);
        let has_others = host.instructions.is_some();
        let mut text = hotdesk_surroundings::text(&OWN_FILES, host.kept, has_others, host.caches);
        let [first, second] = RULES;
        let (own, replaced) = if has_others || host.kept != Kept::WithUser {
            self.add_instructions(host, folder.join(second));
            (first, RULES.to_vec())
        } else if let Some(free) = RULES.into_iter().find(|name| !has(state, name)) {
            (free, vec![free])
        } else {
            // Antigravity puts the other file here.
            let users = place(host.kept).join(first);
            let _ = writeln!(text, "\n@[{first}]({})", users.display());
            (first, vec![first])
        };
        self.rules
            .push(Rule::File(File::new(folder.join(own), text)));
        replaced
    }

    /// The names of what Antigravity should find directly in its folder
    fn entries(&mut self, host: &Host, state: &Path) -> BTreeSet<OsString> {
        let mut names = BTreeSet::new();
        let mut is_complete = true;
        for entry in fs::read_dir(state).into_iter().flatten().flatten() {
            names.insert(entry.file_name());
            if names.len() > MAX_ENTRIES {
                names.pop_last();
                is_complete = false;
            }
        }
        if !is_complete {
            self.warnings.push(format!(
                "Antigravity does not see everything in {}, because there are more than {MAX_ENTRIES} files and \
                 folders. The VM only gets the first {MAX_ENTRIES} in alphabetical order, and what Antigravity itself \
                 reads",
                state.display()
            ));
        }
        let read = READ.into_iter().filter(|name| has(state, name));
        // It cannot work without these.
        names.extend(read.chain(FOLDERS).map(OsString::from));
        if host.kept != Kept::WithUser {
            let trees = TREES.iter().filter_map(|tree| tree.split('/').next());
            names.extend(trees.map(OsString::from));
        }
        names
    }

    /// Has a file of its own, because Antigravity limits the length of each.
    fn add_instructions(&mut self, host: &Host, target: PathBuf) {
        let instructions = host.instructions.unwrap_or_default();
        if instructions.trim().is_empty() {
            return;
        }
        if instructions.chars().count() > MAX_RULE {
            self.warnings.push(format!(
                "Antigravity cuts off your global instructions, because they have more than {MAX_RULE} characters in \
                 total"
            ));
        }
        self.rules.push(Rule::File(File::new(target, instructions)));
    }

    /// For a VM with another state than Antigravity on the host. The user's files are copied over it.
    pub fn add_copies(&mut self, host: &Host, copies: &mut Copies) {
        let place = place(host.kept);
        let mut from_host = FromHost::new(host.state, &place, host.kept, host.visible);
        // An agent can have deleted them, and Antigravity cannot create them again.
        for name in FOLDERS {
            from_host.need_folder(name);
        }
        for tree in TREES {
            from_host.add_tree(tree, copies);
        }
        for (name, nothing) in FILES {
            let content = read_plain(host.state, Path::new(name), MAX_SETTINGS, copies);
            from_host.add_file(name, content.unwrap_or_else(|| nothing.into()));
        }
        self.warnings.extend(from_host.warnings(NAME));
        self.rules.extend(from_host.into_rules());
    }

    /// Copies what links in a shared state refer to in the Nix store.
    pub fn copy_links(&mut self, host: &Host, copies: &mut Copies) {
        let place = place(host.kept);
        let mut skipped = LINKS.skipped.to_vec();
        if host.instructions.is_some() {
            // Antigravity does not see them, so the VM should not have them anywhere.
            skipped.extend(INSTRUCTIONS);
        }
        let places = Places {
            skipped: &skipped,
            ..LINKS
        };
        let broken =
            hotdesk_state_files::copy_links(host.state, &place, host.visible, &places, copies);
        self.warnings.extend(warn_about_links(NAME, &broken));
    }

    fn link(&mut self, path: PathBuf, destination: PathBuf) {
        self.rules.push(Rule::Link(Link { path, destination }));
    }
}
