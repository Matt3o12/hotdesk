//! The command that runs another program in the VM of a running session.

use std::{env, ffi::OsString, path::Path};

use anyhow::Result;
use hotdesk_folders::real;
use hotdesk_repository::Repository;
use hotdesk_session::{Outcome, running};

use crate::{cli::shell, editor, projects, sessions::choose, settings::Settings};

/// Opens a shell if there is no command. `session` is the name of the session.
pub fn command(
    command: &[OsString],
    session: Option<&str>,
    settings: &Settings,
) -> Result<Outcome> {
    let sessions = running(&settings.cache).sessions;
    let contact = choose(&sessions, session, &settings.home)?;
    contact
        .session
        .log
        .iter()
        .for_each(|log| hotdesk_log::join_session(log));
    let entrance = contact.enter(&settings.cache, &settings.tools)?;
    // It may have been deleted, and does not matter then.
    let current = env::current_dir().ok().map(|current| real(&current));
    let current = current.filter(|current| belongs(current, &entrance.project, &settings.home));
    let folder = current.unwrap_or_else(|| entrance.project.clone());
    let command = if command.is_empty() {
        shell()
    } else {
        hotdesk_dev_shell::inside(command.to_vec())
    };
    hotdesk_exec::run(
        entrance,
        &contact.session.name,
        command,
        folder,
        editor::copies(settings),
    )
}

/// Whether the folder is a part of the project, and not of another one inside of it. Both must be free of links.
fn belongs(folder: &Path, project: &Path, home: &Path) -> bool {
    let root = projects::root(folder, home);
    // Without Git, every folder looks like a project of its own.
    root == project || (folder.starts_with(project) && matches!(Repository::open(root), Ok(None)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_folders_of_the_project_count() {
        let folder = tempfile::tempdir().unwrap();
        let root = real(folder.path());
        for path in ["git/.git", "git/sub", "git/other/.git/objects", "plain/sub"] {
            fs::create_dir_all(root.join(path)).unwrap();
        }
        let belongs = |folder: &str, project: &str| {
            super::belongs(&root.join(folder), &root.join(project), Path::new("/home"))
        };
        for (folder, project, expected) in [
            ("git", "git", true),
            ("git/sub", "git", true),
            ("git/other", "git", false),
            ("git", "git/other", false),
            ("plain", "plain", true),
            ("plain/sub", "plain", true),
            ("plain", "plain/sub", false),
            ("plain", "git", false),
        ] {
            assert_eq!(belongs(folder, project), expected, "{folder} {project}");
        }
    }
}
