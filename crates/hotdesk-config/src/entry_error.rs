//! Says which entry is wrong, for those who want to find all mistakes.

use std::fmt;

use anyhow::{Error, Result};
use hotdesk_notice::printable;

use crate::{Config, Entries, Switch};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Env,
    Files,
    Caches,
}

/// An error that only one entry is the reason for.
#[derive(Debug)]
pub struct EntryError {
    pub section: Section,
    name: String,
    message: String,
}

impl fmt::Display for EntryError {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl Section {
    /// Adds the entry to an error. The message has one line, whatever the entry is called and contains.
    pub fn explain<T>(self, name: &str, result: Result<T>) -> Result<T> {
        result.map_err(|error| {
            Error::msg(EntryError {
                section: self,
                name: name.to_owned(),
                message: printable(&format!("{error:#}")),
            })
        })
    }
}

impl Config {
    /// Goes on without the entry. Returns whether that makes a difference.
    pub fn without(&mut self, error: &EntryError) -> bool {
        let name = &error.name;
        match error.section {
            Section::Env => without(&mut self.env, name),
            Section::Files => without(&mut self.files, name),
            Section::Caches => without(&mut self.caches, name),
        }
    }
}

fn without<T>(entries: &mut Entries<T>, name: &str) -> bool {
    match entries.0.get_mut(name) {
        // If it was only removed, a pattern could apply to it.
        Some(setting) if setting.value.0.is_some() => {
            setting.value = Switch(None);
            true
        }
        // The name itself is wrong.
        Some(_) => entries.0.remove(name).is_some(),
        None => false,
    }
}
