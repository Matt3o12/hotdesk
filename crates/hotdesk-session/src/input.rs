//! What hotdesk does with the user's input besides passing it on.

use std::{path::PathBuf, process::Command};

use anyhow::Result;
use hotdesk_input::{Input, Requests, Setup as Reactions, Shortcut};
use hotdesk_notice::notice;
use hotdesk_paste::Delivery;
use hotdesk_rules::is_inside;
use hotdesk_ssh::Connection;

use crate::Setup;

/// Lets the user paste more than text. `folder` is for copies.
pub fn paste(folder: PathBuf, connection: &Connection, setup: &Setup) -> Option<Shortcut> {
    let clipboard = setup.tools.clipboard.clone()?;
    let connection = connection.clone();
    let plan = setup.plan.clone();
    let allowed = setup.allowed.clone();
    let mut delivery = Delivery::new(hotdesk_paste::Setup {
        clipboard,
        folder,
        is_free: Box::new(move |file| {
            plan.shows(file) || allowed.iter().any(|folder| is_inside(file, folder))
        }),
        delay: setup.delay,
        run: Box::new(move |script| connection.script(script)),
    });
    Some(Shortcut {
        key: hotdesk_paste::KEY,
        react: Box::new(move |keyboard| delivery.react(keyboard)),
    })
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
