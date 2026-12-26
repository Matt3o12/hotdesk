//! Lets the user paste more than text.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::Result;
use hotdesk_notice::notice;
use hotdesk_paste::{Input, Setup};
use hotdesk_rules::Plan;
use hotdesk_ssh::Connection;

/// Changes where ssh reads from. If that is not possible, it reads from the user's terminal, and only text can be pasted.
pub fn watch(
    clipboard: &Path,
    folder: PathBuf,
    connection: &Connection,
    plan: &Plan,
    ssh: &mut Command,
) -> Option<Input> {
    let new = || -> Result<_> {
        let connection = connection.clone();
        let plan = plan.clone();
        let input = Input::new(Setup {
            clipboard: clipboard.to_owned(),
            folder,
            // An agent may have put a file into the clipboard, because some terminals allow that. So it only gets what
            // it can read anyway.
            may_copy: Box::new(move |files| files.iter().all(|file| plan.shows(file))),
            run: Box::new(move |script| connection.script(script)),
        })?;
        let for_ssh = input.for_ssh()?;
        Ok((input, for_ssh))
    };
    match new() {
        Ok((input, for_ssh)) => {
            ssh.stdin(for_ssh);
            Some(input)
        }
        Err(error) => {
            notice(format!("only text can be pasted: {error:#}"));
            None
        }
    }
}
