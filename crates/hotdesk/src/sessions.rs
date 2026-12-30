//! Finds the running session that a command is about.

use std::{env, path::Path};

use anyhow::{Context, Result, bail};
use hotdesk_folders::real;
use hotdesk_session::Contact;

use crate::{projects, question::with_terminal};

/// The session with this name, or that of the current project. Asks if there are several.
pub fn choose<'a>(sessions: &'a [Contact], name: Option<&str>, home: &Path) -> Result<&'a Contact> {
    let Some(name) = name else {
        let current = env::current_dir().context("cannot use the current folder")?;
        let current = real(&current);
        let project = projects::root(&current, home);
        return find(sessions, project)?.with_context(|| {
            format!(
                "no session of {} is running. 'hotdesk list' shows the others, and --vm chooses one of them. \
                 A session that is still being prepared cannot be joined yet",
                project.display()
            )
        });
    };
    with_name(sessions, name).with_context(|| match &names(sessions)[..] {
        [] => format!("there is no session '{name}', and no other one runs either"),
        names => format!(
            "there is no session '{name}'. Running are: {}",
            names.join(", ")
        ),
    })
}

pub fn with_name<'a>(sessions: &'a [Contact], name: &str) -> Option<&'a Contact> {
    sessions.iter().find(|one| one.session.name == name)
}

fn names(sessions: &[Contact]) -> Vec<&str> {
    let names = sessions.iter().map(|one| one.session.name.as_str());
    names.collect()
}

/// The session of this project, if one is running. Asks if there are several.
pub fn find<'a>(sessions: &'a [Contact], project: &Path) -> Result<Option<&'a Contact>> {
    let found = sessions.iter();
    let found: Vec<_> = found
        .filter(|one| one.session.project == project.to_string_lossy())
        .collect();
    let names: Vec<_> = found.iter().map(|one| one.session.name.as_str()).collect();
    match &found[..] {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        _ => {
            let question = ["Several sessions of this project are running. Which one?".to_owned()];
            let Some(chosen) = with_terminal(|terminal| terminal.choose(&question, &names)) else {
                bail!(
                    "several sessions of this project are running, and --vm chooses one of them: {}",
                    names.join(", ")
                );
            };
            let chosen = chosen?;
            let mut found = found.into_iter();
            Ok(found.find(|one| one.session.name == chosen))
        }
    }
}
