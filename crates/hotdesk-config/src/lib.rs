//! hotdesk's settings: what the user has written into files, and which of several sources wins.
//!
//! This only says what the user wants. Whether it is possible is decided by those who use it.

mod binary_cache;
mod built_in;
mod choice;
mod config;
mod default_profile;
mod delay;
mod document;
mod entry;
mod entry_error;
mod host_path;
mod instructions;
mod key;
mod layer;
mod memory;
mod profile;
mod query;
mod refresh;
mod return_memory;
mod setting;
mod show;
mod size;
mod state;
mod written;

pub use crate::{
    binary_cache::BinaryCache,
    built_in::BuiltIn,
    choice::Choice,
    config::{Cargo, Config, Dialogs, Docker, Editor, Git, Kvm, Layer, Nix, Paste, Rosetta},
    delay::Delay,
    document::Global,
    entry::{Cache, File, Kind, Mount, Port, Switch, Variable},
    entry_error::{EntryError, Section},
    host_path::resolve,
    instructions::Instructions,
    key::Key,
    memory::Memory,
    profile::{Agent, Chosen, Limits, Profiles, State, is_name},
    query::Query,
    refresh::Refresh,
    return_memory::ReturnMemory,
    setting::{Entries, Setting, Source},
    show::quote,
    size::Host,
    state::StateChoice,
    written::Written,
};
