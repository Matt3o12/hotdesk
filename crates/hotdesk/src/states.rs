//! The commands to look after the states of agents that only VMs use.

use std::io::{Write, stdout};

use anyhow::{Result, ensure};
use hotdesk_notice::{notice, printable, size};
use hotdesk_states::{Found, States};
use hotdesk_stored::Owner;

use crate::{
    agent_state,
    cli::StateAction,
    owners::{Lists, describe, of_folder, stored_profile},
    projects::folder_or_current,
    question::confirm_deletion,
    settings::Settings,
};

/// Runs a command that shows or deletes states. Without one, shows them.
pub fn command(action: Option<&StateAction>, settings: &Settings) -> Result<()> {
    let states = agent_state::states(settings);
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
            of(&all, &Owner::Key(key.clone())),
            format!("with the key '{key}'"),
        ),
        Some(StateAction::Delete {
            profile: Some(name),
            ..
        }) => {
            let name = stored_profile(name, settings)?;
            let which = format!("of the profile '{name}'");
            (of(&all, &Owner::Profile(name)), which)
        }
        Some(StateAction::Delete { project, .. }) => {
            let folder = folder_or_current(project.as_deref())?;
            let found = of_folder(&all, |found| &found.place.owner, &folder, &settings.home)?;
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

fn of(all: &[Found], owner: &Owner) -> Vec<Found> {
    let found = all.iter().filter(|found| found.place.owner == *owner);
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
    if !confirm_deletion(question, "")? {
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
