//! Links in Claude's state that lead out of it.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{Host, store::Copies};

/// Folders in the state with what the user has written. The others can be huge, and Claude itself
/// fills them.
const FOLDERS: &[&str] = &[
    "agents",
    "commands",
    "hooks",
    "output-styles",
    "rules",
    "skills",
    "themes",
    "workflows",
];

const MAX_DEPTH: usize = 8;

/// Copies what links into the Nix store refer to. Returns the links that will not work.
pub fn copy(host: &Host, copies: &mut Copies) -> Vec<PathBuf> {
    let mut broken = Vec::new();
    follow(host, Path::new(""), 0, copies, &mut broken);
    broken.sort();
    broken
}

fn follow(
    host: &Host,
    folder: &Path,
    depth: usize,
    copies: &mut Copies,
    broken: &mut Vec<PathBuf>,
) {
    let Ok(entries) = fs::read_dir(host.state.join(folder)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = folder.join(entry.file_name());
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_symlink() {
            // The settings are handled on their own.
            if name != Path::new(crate::SETTINGS) && !works(host, &entry.path(), copies) {
                broken.push(name);
            }
        } else if kind.is_dir()
            && depth < MAX_DEPTH
            && (depth > 0 || FOLDERS.iter().any(|folder| name == Path::new(folder)))
        {
            follow(host, &name, depth + 1, copies, broken);
        }
    }
}

fn works(host: &Host, link: &Path, copies: &mut Copies) -> bool {
    let Ok(destination) = fs::read_link(link) else {
        return true;
    };
    if copies.contains(&destination) {
        return copies.add(&destination);
    }
    // It may be broken on the host as well.
    !link.exists() || host.sees(link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Programs;
    use std::os::unix::fs::symlink;

    #[test]
    fn only_links_that_name_the_store_are_copied() {
        let folder = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        let store = home.join("store");
        let state = home.join(".claude");
        for path in ["store/a", ".claude/rules", "dotfiles"] {
            fs::create_dir_all(home.join(path)).unwrap();
        }
        let file = store.join("a/file");
        fs::write(&file, "text").unwrap();
        symlink(&file, state.join("rules/direct.md")).unwrap();
        // The VM does not have the link in the middle.
        symlink(&file, home.join("dotfiles/file")).unwrap();
        symlink(home.join("dotfiles/file"), state.join("CLAUDE.md")).unwrap();

        let programs = Programs::new("");
        let mut copies = Copies::of(&store, &programs);
        let host = Host {
            home: &home,
            project: &home.join("project"),
            state: &state,
            visible: std::slice::from_ref(&state),
            caches: &[],
            programs: &programs,
        };
        assert_eq!(copy(&host, &mut copies), [Path::new("CLAUDE.md")]);
        assert_eq!(copies.into_files().count(), 1);
    }
}
