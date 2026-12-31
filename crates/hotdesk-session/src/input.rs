//! What hotdesk does with the user's input besides passing it on.

use std::{path::PathBuf, process::Command};

use anyhow::Result;
use hotdesk_input::{Input, Requests, Setup as Reactions, Shortcut};
use hotdesk_notice::notice;
use hotdesk_paste::Delivery;
use hotdesk_rules::{Plan, is_inside};
use hotdesk_ssh::Connection;

use crate::Paste;

/// Lets the user paste more than text into a VM with this plan. `folder` is for copies.
pub fn paste(paste: &Paste, plan: &Plan, folder: PathBuf, connection: &Connection) -> Shortcut {
    let Paste {
        clipboard,
        allowed,
        delay,
    } = paste.clone();
    let connection = connection.clone();
    let plan = plan.clone();
    let mut delivery = Delivery::new(hotdesk_paste::Setup {
        clipboard,
        folder,
        is_free: Box::new(move |file| {
            plan.shows(file) || allowed.iter().any(|folder| is_inside(file, folder))
        }),
        delay,
        run: Box::new(move |script| connection.script(script)),
    });
    Shortcut {
        key: hotdesk_paste::KEY,
        react: Box::new(move |keyboard| delivery.react(keyboard)),
    }
}

/// Changes where ssh reads from, and how it writes, if there is a reason for that. If that is not possible, it uses the
/// user's terminal directly.
pub fn watch(
    shortcut: Option<Shortcut>,
    requests: Option<Requests>,
    ssh: &mut Command,
) -> Option<Input> {
    if shortcut.is_none() && requests.is_none() {
        return None;
    }
    let new = || -> Result<_> {
        let mut input = Input::new(Reactions { shortcut, requests })?;
        input.attach(ssh)?;
        Ok(input)
    };
    new()
        .inspect_err(|error| {
            notice(format!(
                "only text can be pasted, and files open in the editor of the VM: {error:#}"
            ));
        })
        .ok()
}
