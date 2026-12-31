//! Reads the folder on the host in which an agent keeps its state.
//!
//! An agent can write to the folder, so nothing in it decides which files the next VM gets a copy of. The only exception
//! is the Nix store, see [`Copies`]. This does not know which agent it is.

mod from_host;
mod hide;
mod links;
mod preferences;
mod programs;
mod read;
pub mod script;
mod store;

use std::{
    fs::{self, DirBuilder},
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use hotdesk_rules::line;

pub use crate::{
    from_host::{FromHost, Kept},
    hide::hide,
    links::{Places, copy_links, warn_about_links},
    preferences::preferences,
    programs::{Check, Programs},
    read::{Content, read, read_managed, read_plain},
    store::Copies,
};

/// Creates an empty folder for the state, as the agent itself would do. Returns whether it was
/// missing.
pub fn create(folder: &Path) -> Result<bool> {
    if folder.exists() {
        return Ok(false);
    }
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .with_context(|| format!("cannot create {}", folder.display()))?;
    Ok(true)
}

/// Fails if something else than a folder is where an agent should have its state. A missing one will be created, and is
/// empty then.
pub fn check(folder: &Path, agent: &str) -> Result<()> {
    match fs::metadata(folder) {
        Ok(metadata) => ensure!(
            metadata.is_dir(),
            "{} is not a folder, but should contain {agent}'s state",
            folder.display()
        ),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error).with_context(|| format!("cannot use {}", folder.display()));
        }
    }
    Ok(())
}

/// The path without links, if the VM sees it. `folders` have the same path in the VM.
pub fn visible(path: &Path, folders: &[PathBuf]) -> Option<PathBuf> {
    // A link may lead somewhere else.
    let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    folders
        .iter()
        .any(|folder| real.starts_with(folder))
        .then_some(real)
}

/// Calls a function of a script for the VM's root. Whatever is in the paths, they stay arguments.
fn call(function: &'static str, paths: &[&Path]) -> String {
    let paths: Vec<_> = paths.iter().map(|path| path.to_string_lossy()).collect();
    let paths: Vec<_> = paths.iter().map(|path| &**path).collect();
    line(function, &paths)
}

#[cfg(test)]
mod integration {
    use super::*;
    use hotdesk_rules::Rule;
    use std::process::Command;

    /// Only names what root would do.
    const STUBS: &str = r#"
        report() { printf '<%s>' "$@"; echo; }
        mount() { report mount "$@"; }
        rm() { report rm "$@"; }
        runuser() { report runuser "$@"; }
        realpath() { shift; echo "$1"; }
    "#;

    fn run(script: &str) -> String {
        let folder = tempfile::tempdir().unwrap();
        let output = Command::new("sh")
            .args(["-euc", &format!("{STUBS}{script}")])
            .current_dir(folder.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stderr, b"");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    fn names_stay_arguments_for_root() {
        let folder = tempfile::tempdir().unwrap();
        let state = fs::canonicalize(folder.path()).unwrap();
        let programs = Programs::new("");
        for name in [
            "a b",
            "a; touch b",
            "it's; touch b; '",
            "$(touch b)",
            "`touch b`",
            "a\ntouch b",
            "\"$HOME\" *",
            "-rf",
        ] {
            fs::write(state.join(name), "text").unwrap();
            // The place in the VM is the same folder, so that the file is there.
            let rules = hide(&state, &state, true, &[name], &[]).unwrap();
            let [_, Rule::Script(script)] = rules else {
                panic!("no script");
            };
            let file = state.join(name);
            let empty = "/home/agent/.hotdesk/empty";
            let expected = format!(
                "<mount><--no-canonicalize><--bind><--><{empty}><{}>\n",
                file.display()
            );
            assert_eq!(run(&script), expected);

            let kept = Kept::ForVms(Path::new("/states/a"));
            let mut from = FromHost::new(&state, &state, kept, &[]);
            from.need_folder(name);
            from.add_file(name, "");
            from.add_tree(name, &mut Copies::new(&programs));
            let Some(Rule::Script(script)) = from.into_rules().last() else {
                panic!("no script");
            };
            let output = run(&script);
            let file = file.display();
            let staged = format!("/home/agent/.hotdesk/from-host/{name}");
            for expected in [
                format!("<rm><-rf><--><{file}>\n"),
                format!("<runuser><-u><agent><--><mkdir><-p><--><{file}>\n"),
                format!("<mount><--no-canonicalize><--bind><--><{staged}><{file}>\n"),
            ] {
                assert!(output.contains(&expected), "{output}");
            }
        }
    }
}
