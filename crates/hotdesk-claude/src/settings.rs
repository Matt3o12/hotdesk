//! Reads the user's settings, and tells them what is different in the VM.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;
use hotdesk_rules::{File, Rule};
use hotdesk_state_files::{Content, Copies, Kept, read};

use crate::{
    Host, SETTINGS, Section,
    changes::{self, Changes},
};

/// More than anybody writes by hand.
pub const MAX_SETTINGS: u64 = 2 << 20;

const NOT_ADAPTED: &str =
    "hotdesk cannot adapt them to the VM. Hooks may fail, and rules for files in ~/ do not apply";

/// The settings of the user
pub struct Settings {
    pub content: Vec<u8>,
    /// Where they are in the Nix store, if the state only has a link
    stored: Option<PathBuf>,
    /// Whether hotdesk has changed them
    is_changed: bool,
}

impl Section {
    /// Replaces the user's settings with adjusted ones, if there is something to adjust.
    pub fn add_settings(&mut self, host: &Host, target: &Path, copies: &mut Copies) -> Result<()> {
        let Some(settings) = self.read_settings(host, copies)? else {
            return Ok(());
        };
        match settings.stored {
            Some(path) => copies.insert(&path, settings.content),
            None if settings.is_changed => {
                let file = File::new(target.join(SETTINGS), settings.content);
                self.rules.push(Rule::Cover(file));
            }
            None => {}
        }
        Ok(())
    }

    /// The user's settings as they fit to the VM, if there are any that can be read
    pub fn read_settings(&mut self, host: &Host, copies: &mut Copies) -> Result<Option<Settings>> {
        let path = host.state.join(SETTINGS);
        let (content, stored) = match read(&path, MAX_SETTINGS)? {
            Content::Missing => return Ok(None),
            Content::File(content) => (content, None),
            Content::TooLarge => {
                self.has_unknown_settings = true;
                self.warnings.push(format!(
                    "your settings in {} are too large, so {}",
                    path.display(),
                    without_changes(host, &path)
                ));
                return Ok(None);
            }
            Content::Link => {
                let destination = fs::read_link(&path).unwrap_or_default();
                match copies.read(&destination) {
                    Some(content) if copies.contains(&destination) => (content, Some(destination)),
                    // Broken on the host as well
                    _ if !path.exists() => return Ok(None),
                    _ => {
                        self.has_unknown_settings = true;
                        self.warnings.push(format!(
                            "your settings in {} are a link to another folder, so {}. A file, or a link into the \
                             Nix store, works",
                            path.display(),
                            without_changes(host, &path)
                        ));
                        return Ok(None);
                    }
                }
            }
        };
        let adjusted = changes::adjust(&content, host, copies);
        let is_changed = adjusted.as_ref().is_some_and(|(value, _)| {
            serde_json::from_slice(&content).ok().as_ref() != Some(value)
        });
        let content = match &adjusted {
            Some((value, _)) if is_changed => serde_json::to_vec_pretty(value)?,
            _ => content,
        };
        if let Some((value, changes)) = adjusted {
            self.warn_about_settings(&changes);
            self.settings = Some(value);
        }
        Ok(Some(Settings {
            content,
            stored,
            is_changed,
        }))
    }

    fn warn_about_settings(&mut self, changes: &Changes) {
        for name in &changes.cloud {
            self.warn_about_cloud(name);
        }
        for name in &changes.local_api {
            self.warn_about_local_api(name);
        }
        if !changes.left_out.is_empty() {
            self.uncertain_warnings.push(format!(
                "some of your settings for Claude do not work in the VM and are left out: {}",
                changes.left_out.join(", ")
            ));
        }
        if !changes.logins.is_empty() {
            self.warnings.push(format!(
                "a state for VMs does not get these of your settings for Claude, because they are or may contain a login: {}",
                changes.logins.join(", ")
            ));
        }
        if !changes.blocking.is_empty() {
            self.uncertain_warnings.push(format!(
                "the VM lacks a program for a hook that must not fail, so Claude will be blocked: {}",
                changes.blocking.join(", ")
            ));
        }
        if !changes.unchecked.is_empty() {
            self.uncertain_warnings.push(format!(
                "cannot tell whether all of your hooks work in the VM. Not checked: {}",
                changes.unchecked.join(", ")
            ));
        }
        if changes.has_sandbox {
            self.warnings.push(
                "Claude's command sandbox is off in the VM, so your limits for files and hosts do \
                 not hold for every command that Claude runs"
                    .to_owned(),
            );
        }
    }
}

/// What it means that hotdesk has not read the settings. Rules for permissions could be among them, so the user has to
/// know. Another state only gets what hotdesk has read.
fn without_changes(host: &Host, path: &Path) -> &'static str {
    if host.kept == Kept::WithUser && host.sees(path) {
        NOT_ADAPTED
    } else {
        "Claude runs without them, and without the limits in them"
    }
}
