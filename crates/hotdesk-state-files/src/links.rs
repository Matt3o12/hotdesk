//! Links in an agent's state that lead out of it.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use crate::{Copies, visible};

const MAX_DEPTH: usize = 8;

/// Where to look for links. All paths are relative to the state.
#[derive(Debug)]
pub struct Places<'a> {
    /// Links directly in these folders count. An empty path is the state itself.
    pub folders: &'a [&'a str],
    /// Links anywhere in these count. The folder around each of them has to be one of `folders`.
    pub trees: &'a [&'a str],
    /// Links that somebody else handles
    pub skipped: &'a [&'a str],
}

/// Copies what links into the Nix store refer to. Returns the links that will not work. `visible` are the folders that
/// have the same path in the VM, and `mounted` is where the state is there.
pub fn copy_links(
    state: &Path,
    mounted: &Path,
    visible: &[PathBuf],
    places: &Places,
    copies: &mut Copies,
) -> Vec<PathBuf> {
    let mut search = Search {
        state,
        mounted,
        visible,
        places,
        copies,
        broken: Vec::new(),
    };
    search.follow(Path::new(""), 0);
    search.broken.sort();
    search.broken
}

/// Where a link in the state leads in the VM, or nothing if it does not work there. `name` is relative to the state.
pub(crate) fn destination(
    state: &Path,
    mounted: &Path,
    name: &Path,
    visible: &[PathBuf],
    copies: &mut Copies,
) -> Option<PathBuf> {
    const NONE: &Places = &Places {
        folders: &[],
        trees: &[],
        skipped: &[],
    };
    let mut search = Search {
        state,
        mounted,
        visible,
        places: NONE,
        copies,
        broken: Vec::new(),
    };
    let destination = fs::read_link(state.join(name)).ok()?;
    search.works(name).then_some(destination)
}

/// For a message. There can be many.
pub fn name_links(links: &[PathBuf]) -> String {
    const SHOWN: usize = 3;
    let shown = links.iter().take(SHOWN);
    let mut names: Vec<_> = shown.map(|path| path.display().to_string()).collect();
    if links.len() > SHOWN {
        names.push(format!("and {} more", links.len() - SHOWN));
    }
    names.join(", ")
}

struct Search<'a, 'b> {
    state: &'a Path,
    mounted: &'a Path,
    visible: &'a [PathBuf],
    places: &'a Places<'a>,
    copies: &'a mut Copies<'b>,
    broken: Vec<PathBuf>,
}

impl Search<'_, '_> {
    /// `depth` is how far this is below one of the trees, or 0 outside of them.
    fn follow(&mut self, folder: &Path, depth: usize) {
        let Ok(entries) = fs::read_dir(self.state.join(folder)) else {
            return;
        };
        for entry in entries.flatten() {
            let name = folder.join(entry.file_name());
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let is_in = |places: &[&str]| places.iter().any(|place| name == Path::new(place));
            if kind.is_symlink() {
                if !is_in(self.places.skipped) && !self.works(&name) {
                    self.broken.push(name);
                }
            } else if kind.is_dir() && depth < MAX_DEPTH {
                if depth > 0 || is_in(self.places.trees) {
                    self.follow(&name, depth + 1);
                } else if is_in(self.places.folders) {
                    self.follow(&name, 0);
                }
            }
        }
    }

    /// `name` is relative to the state.
    fn works(&mut self, name: &Path) -> bool {
        let link = self.state.join(name);
        let Ok(destination) = fs::read_link(&link) else {
            return true;
        };
        if self.copies.contains(&destination) {
            return self.copies.add(&destination);
        }
        // It may be broken on the host as well.
        !link.exists()
            || visible(&link, self.visible).is_some() && self.is_in_vm(name, &destination)
    }

    /// Whether the VM has the place that a relative link means there. The state can be in another folder than on the host.
    fn is_in_vm(&self, name: &Path, destination: &Path) -> bool {
        if destination.is_absolute() {
            return true;
        }
        let mut path = self.mounted.join(name);
        path.pop();
        for part in destination.components() {
            if part == Component::ParentDir {
                path.pop();
            } else {
                path.push(part);
            }
        }
        let mut folders = self.visible.iter().map(PathBuf::as_path);
        path.starts_with(self.mounted) || folders.any(|folder| path.starts_with(folder))
    }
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
        let places = Places {
            folders: &[""],
            trees: &["rules"],
            skipped: &[],
        };
        let visible = std::slice::from_ref(&state);
        let broken = copy_links(&state, &state, visible, &places, &mut copies);
        assert_eq!(broken, [Path::new("CLAUDE.md")]);
        assert_eq!(copies.into_files().count(), 1);
    }

    #[test]
    fn relative_links_have_to_work_from_the_place_in_the_vm() {
        let folder = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        let state = home.join("state");
        for path in ["state/rules", "project"] {
            fs::create_dir_all(home.join(path)).unwrap();
        }
        for path in ["state/file", "project/file"] {
            fs::write(home.join(path), "").unwrap();
        }
        for (link, destination) in [
            ("inside", "file"),
            ("rules/inside", "../file"),
            ("outside", "../project/file"),
            ("rules/outside", "../../project/file"),
        ] {
            symlink(destination, state.join(link)).unwrap();
        }
        symlink(home.join("project/file"), state.join("absolute")).unwrap();
        let places = Places {
            folders: &[""],
            trees: &["rules"],
            skipped: &[],
        };
        let programs = Programs::new("");
        let visible = [state.clone(), home.join("project")];
        let broken = |mounted: &Path| {
            let mut copies = Copies::new(&programs);
            copy_links(&state, mounted, &visible, &places, &mut copies)
        };
        let outside = ["outside", "rules/outside"].map(PathBuf::from);
        assert_eq!(broken(&home.join("deeper/state")), outside);
        assert_eq!(broken(Path::new("/elsewhere/state")), outside);
        // The same folder as on the host, or one next to it
        assert_eq!(broken(&state), [] as [PathBuf; 0]);
        assert_eq!(broken(&home.join("other")), [] as [PathBuf; 0]);
    }

    #[test]
    fn only_some_folders_are_searched() {
        let folder = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        let state = home.join("state");
        fs::write(home.join("secret"), "").unwrap();
        for path in ["a/tree/x/y", "a/other", "b", "tree"] {
            fs::create_dir_all(state.join(path)).unwrap();
        }
        for link in [
            "a/1",
            "a/skipped",
            "a/tree/x/y/2",
            "a/other/3",
            "b/4",
            "tree/5",
            "6",
        ] {
            symlink(home.join("secret"), state.join(link)).unwrap();
        }
        let places = Places {
            folders: &["", "a"],
            trees: &["a/tree"],
            skipped: &["a/skipped"],
        };
        let programs = Programs::new("");
        let mut copies = Copies::new(&programs);
        let broken = copy_links(&state, &state, &[], &places, &mut copies);
        assert_eq!(broken, ["6", "a/1", "a/tree/x/y/2"].map(PathBuf::from));
        assert_eq!(name_links(&broken), "6, a/1, a/tree/x/y/2");
        assert_eq!(
            name_links(&[&broken[..], &broken[..]].concat()),
            "6, a/1, a/tree/x/y/2, and 3 more"
        );
        assert_eq!(copies.into_files().count(), 0);
    }
}
