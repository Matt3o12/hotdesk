//! The commands to look after the states of agents that only VMs use.

use std::{
    io::{Write, stdout},
    path::Path,
};

use anyhow::{Context, Result, ensure};
use hotdesk_config::Key;
use hotdesk_notice::{notice, printable, size};
use hotdesk_states::{Found, States};
use hotdesk_stored::Owner;

use crate::{
    cli::StateAction,
    owners::{Lists, describe, of_folder},
    projects::folder_or_current,
    question,
    settings::Settings,
    state,
};

/// Runs a command that shows or deletes states. Without one, shows them.
pub fn command(action: Option<&StateAction>, settings: &Settings) -> Result<()> {
    let states = state::states(settings);
    let is_dry = matches!(action, Some(StateAction::Delete { dry_run: true, .. }));
    if !is_dry && let Err(error) = states.finish_deletions() {
        notice(format!("{error:#}"));
    }
    let all = states.list()?;
    for folder in states.unknown()? {
        notice(format!(
            "{} is from another version of hotdesk, or damaged. hotdesk neither uses nor deletes it",
            folder.display()
        ));
    }
    let (found, which) = match action {
        None | Some(StateAction::List) => {
            if all.is_empty() {
                notice("there are no states that only VMs use");
            }
            return print(&all);
        }
        Some(StateAction::Delete { key: Some(key), .. }) => (
            of(&all, &|owner| *owner == Owner::Key(key.clone())),
            format!("with the key '{key}'"),
        ),
        Some(StateAction::Delete {
            profile: Some(name),
            ..
        }) => (
            of(&all, &|owner| *owner == Owner::Profile(name.clone())),
            format!("of the profile '{name}'"),
        ),
        Some(StateAction::Delete { project, .. }) => {
            let folder = folder_or_current(project.as_deref())?;
            let found = of_folder(
                &folder,
                &settings.home,
                &|matches| Ok(all.iter().any(|found| matches(&found.place.owner))),
                &|matches| Ok(of(&all, matches)),
            )?;
            (found, format!("for {}", folder.display()))
        }
    };
    ensure!(
        !found.is_empty(),
        "there are no states {which}. 'hotdesk state' lists those that exist"
    );
    if is_dry {
        print(&found)?;
        notice(
            "nothing was deleted. Without --dry-run, hotdesk asks whether it should delete this",
        );
        return Ok(());
    }
    delete(&states, &found, settings)
}

fn of(all: &[Found], matches: &dyn Fn(&Owner) -> bool) -> Vec<Found> {
    let found = all.iter().filter(|found| matches(&found.place.owner));
    found.cloned().collect()
}

/// Shows them, and deletes them if the user agrees.
fn delete(states: &States, found: &[Found], settings: &Settings) -> Result<()> {
    print(found)?;
    // Nobody has to answer a question for nothing.
    ensure!(
        !found.iter().any(|found| found.is_used),
        "a session uses one of these states. End it first, 'hotdesk list' shows it"
    );
    let question =
        "Delete this for ever, with all conversations and the login? Nothing can restore it";
    let is_sure = question::with_terminal(|terminal| terminal.confirm(question))
        .context("nothing was deleted, because hotdesk asks before that and needs a terminal")??;
    if !is_sure {
        notice("nothing was deleted");
        return Ok(());
    }
    let places: Vec<_> = found.iter().map(|found| found.place.clone()).collect();
    states.delete(&places, &|| hotdesk_session::end_dead(&settings.cache))?;
    let bytes = found.iter().map(|found| found.size.bytes).sum();
    notice(format!("deleted ({})", size(bytes)));
    Ok(())
}

fn print(all: &[Found]) -> Result<()> {
    let mut stdout = stdout();
    let mut lists = Lists::new();
    let width = all.iter().map(|found| found.place.agent.len()).max();
    let width = width.unwrap_or_default();
    for Found {
        place,
        size: space,
        is_used,
    } in all
    {
        let mut space_text = size(space.bytes);
        if !space.is_complete {
            space_text.insert_str(0, "> ");
        }
        writeln!(
            stdout,
            "{space_text:>10}  {:width$}  {}{}",
            printable(&place.agent),
            describe(&place.owner, &mut lists),
            if *is_used { "  (in use)" } else { "" }
        )?;
    }
    Ok(())
}

/// What somebody can name to delete a state
#[derive(Default)]
pub struct Existing {
    pub keys: Vec<String>,
    pub profiles: Vec<String>,
}

/// `folder` is the one with all states.
pub fn existing(folder: &Path) -> Result<Existing> {
    let mut existing = Existing::default();
    for place in States::new(folder.to_owned()).places()? {
        match place.owner {
            Owner::Key(key) if key == Key::Global.to_string() => existing.keys.push(key),
            Owner::Profile(name) => existing.profiles.push(name),
            _ => {}
        }
    }
    existing.keys.dedup();
    Ok(existing)
}
