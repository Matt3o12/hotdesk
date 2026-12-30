//! Lets the user paste more than text.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::Result;
use hotdesk_input::{Input, Setup as Reactions, Shortcut};
use hotdesk_notice::notice;
use hotdesk_paste::Delivery;
use hotdesk_rules::is_inside;
use hotdesk_ssh::Connection;

use crate::Setup;

/// Changes where ssh reads from, and how it writes. If that is not possible, it uses the user's terminal directly, and
/// only text can be pasted.
pub fn watch(
    clipboard: &Path,
    folder: PathBuf,
    connection: &Connection,
    setup: &Setup,
    ssh: &mut Command,
) -> Option<Input> {
    let new = || -> Result<_> {
        let connection = connection.clone();
        let plan = setup.plan.clone();
        let allowed = setup.allowed.clone();
        let mut delivery = Delivery::new(hotdesk_paste::Setup {
            clipboard: clipboard.to_owned(),
            folder,
            is_free: Box::new(move |file| {
                plan.shows(file) || allowed.iter().any(|folder| is_inside(file, folder))
            }),
            delay: setup.delay,
            run: Box::new(move |script| connection.script(script)),
        });
        let mut input = Input::new(Reactions {
            shortcut: Some(Shortcut {
                key: hotdesk_paste::KEY,
                react: Box::new(move |keyboard| delivery.react(keyboard)),
            }),
            requests: None,
        })?;
        let for_ssh = input.for_ssh()?;
        Ok((input, for_ssh))
    };
    match new() {
        Ok((input, (stdin, stdout))) => {
            ssh.stdin(stdin);
            if let Some(stdout) = stdout {
                ssh.stdout(stdout);
            }
            Some(input)
        }
        Err(error) => {
            notice(format!("only text can be pasted: {error:#}"));
            None
        }
    }
}
