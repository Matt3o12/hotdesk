//! Hides files of the state from an agent that shares the folder with the host.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Result, bail};
use hotdesk_rules::{File, HOME, Rule};

use crate::call;

/// A function for the VM's root
const HIDE: &str = include_str!("hide.sh");

/// Lets files of the state look empty in the VM. `state` is the folder on the host, without links, and `place` leads to it
/// in the VM. `is_same` is whether the VM also has it at the path of the host.
///
/// This fails if the VM sees one of the files in another folder as well, such as the project. It would be empty there, too,
/// and the agent could add that to a commit.
pub fn hide(
    state: &Path,
    place: &Path,
    is_same: bool,
    names: &[&str],
    visible: &[PathBuf],
) -> Result<[Rule; 2]> {
    let empty = Path::new(HOME).join(".hotdesk/empty");
    let mut script = HIDE.to_owned();
    for name in names {
        let file = state.join(name);
        if let Some(folder) = other_folder(state, is_same, &file, visible) {
            bail!(
                "global-instructions does not work here. It hides {} from the agent, but this file is also in {}, where \
                 the VM would see it empty as well",
                file.display(),
                folder.display()
            );
        }
        script.push_str(&call("hide_file", &[&empty, &place.join(name)]));
    }
    Ok([Rule::File(File::new(empty, [])), Rule::Script(script)])
}

/// Another folder of the VM that has this place of the state in it
fn other_folder<'a>(
    state: &Path,
    is_same: bool,
    file: &Path,
    visible: &'a [PathBuf],
) -> Option<&'a Path> {
    file.symlink_metadata().ok()?;
    let usual = file.parent()?;
    let real = fs::canonicalize(usual).ok()?;
    // Without a link, the file is only somewhere else if the state has the same path in the VM as on the host.
    if real == usual && !is_same {
        return None;
    }
    let mut others: Vec<_> = visible
        .iter()
        .filter(|other| real.starts_with(other))
        .collect();
    // The state itself is one of them, and the project can be the same folder.
    if let Some(own) = others.iter().position(|other| *other == state) {
        others.remove(own);
    }
    others.first().map(|other| other.as_path())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const PLACE: &str = "/home/agent/.tool";

    #[test]
    fn only_the_state_itself_is_hidden() {
        let folder = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(folder.path()).unwrap();
        let (state, project) = (&root.join("state"), root.join("project"));
        for folder in [state.join("config"), project.join("a")] {
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("RULES.md"), "text").unwrap();
        }
        fs::write(state.join("RULES.md"), "text").unwrap();
        let hide_in = |state: &Path, is_same, visible: &[&Path]| {
            let visible: Vec<_> = visible.iter().map(|path| path.to_path_buf()).collect();
            let names = ["RULES.md", "config/RULES.md"];
            let rules = hide(state, Path::new(PLACE), is_same, &names, &visible)?;
            let [_, Rule::Script(script)] = rules else {
                panic!("no script");
            };
            anyhow::Ok(script)
        };
        for is_same in [true, false] {
            let script = hide_in(state, is_same, &[&project, state]).unwrap();
            assert!(script.contains(" '/home/agent/.tool/config/RULES.md'\n"));
        }
        // The project contains the state, or is the same folder.
        for other in [&root, state] {
            let error = hide_in(state, true, &[other, state]).unwrap_err();
            assert!(error.to_string().contains("state/RULES.md"), "{error}");
            hide_in(state, false, &[other, state]).unwrap();
        }

        // Only the link itself is covered then.
        fs::remove_file(state.join("RULES.md")).unwrap();
        symlink(project.join("a/RULES.md"), state.join("RULES.md")).unwrap();
        hide_in(state, false, &[&project, state]).unwrap();
        // This would be in the project.
        fs::remove_dir_all(state.join("config")).unwrap();
        symlink(project.join("a"), state.join("config")).unwrap();
        for is_same in [true, false] {
            let error = hide_in(state, is_same, &[&project, state]).unwrap_err();
            assert!(error.to_string().contains("config/RULES.md"), "{error}");
        }
        hide_in(state, true, &[state]).unwrap();
    }
}
