//! VMs in which no user works.

use std::{
    ffi::OsString,
    fs::File,
    io::{IsTerminal, stderr},
    os::fd::AsFd,
    path::Path,
    process::Stdio,
};

use anyhow::{Error, Result, ensure};
use hotdesk_rules::Plan;
use hotdesk_ssh::{Client, Program};
use hotdesk_terminal::Terminal;
use rustix::termios::tcgetwinsize;

use crate::{
    Outcome, Programs, Setup, Signals, outcome,
    start::{Extra, Prestart, program_disks},
    storing::Storing,
    vm::{End, check_clean, store_disk},
};

/// The disk that a VM prepares
const NEW_DISK: &str = "new.img";

/// What only a VM gets that prepares a disk for later sessions.
pub struct Preparation<'a> {
    /// What to run in the VM.
    pub command: Vec<OsString>,
    /// What the VM receives from the host. It must not keep anything.
    pub plan: &'a Plan,
    pub programs: Vec<Programs>,
    /// How the VM recognises the new disk, as in [`Programs::serial`]
    pub serial: &'static str,
    /// Creates it at this path.
    pub create: &'a dyn Fn(&Path) -> Result<()>,
    /// The program leaves this file in the VM if it succeeds.
    pub result: &'a str,
    /// Receives what the program writes to standard output, instead of the user.
    pub log: Option<&'a File>,
    /// A script for the VM's root, after the program has succeeded. It has to unmount the disk.
    pub finish: &'a str,
    /// Receives the disk once the VM is gone, and the content of the file. The disk is deleted if it is not moved.
    pub keep: &'a dyn Fn(&Path, &[u8]) -> Result<()>,
}

/// Runs a program that writes to a new disk, which is kept if this succeeds. What the program
/// writes goes to standard error, and it gets no input.
pub fn prepare(setup: &Setup, preparation: &Preparation, signals: &Signals) -> Result<Outcome> {
    ensure!(
        preparation.plan.kept().is_empty(),
        "a VM that prepares a disk must not see caches"
    );
    let terminal = Terminal::save();
    let result = prepare_in_vm(setup, preparation, signals);
    terminal.restore();
    outcome(result, signals)
}

/// Starts a VM with this plan only to find out whether it works. The script for its root has to succeed.
pub fn try_out(setup: &Setup, plan: &Plan, script: &str, signals: &Signals) -> Result<Outcome> {
    let result = try_out_in_vm(setup, plan, script, signals);
    outcome(result, signals)
}

fn prepare_in_vm(setup: &Setup, preparation: &Preparation, signals: &Signals) -> Result<u8, End> {
    let mut extra: Vec<_> = program_disks(&preparation.programs).collect();
    extra.push(Extra {
        file: NEW_DISK.to_owned(),
        serial: Some(preparation.serial.to_owned()),
        create: Box::new(preparation.create),
    });
    let prestart = Prestart::new(setup, preparation.plan, extra, None, signals)?;
    let mut environment = preparation.plan.variables.clone();
    if let Ok(size) = tcgetwinsize(stderr()) {
        environment.push(("COLUMNS".to_owned(), size.ws_col.to_string().into()));
    }
    let program = Program {
        id: String::new(),
        command: preparation.command.clone(),
        folder: None,
        environment,
        // Programs show their progress differently then.
        terminal: preparation.log.is_none() && stderr().is_terminal(),
        stops: None,
    };
    let mut ssh = prestart.relay_main_program(&program)?;
    let output = match preparation.log {
        Some(log) => log.as_fd().try_clone_to_owned(),
        None => stderr().as_fd().try_clone_to_owned(),
    };
    ssh.stdin(Stdio::null())
        .stdout(output.map_err(Error::from)?);

    let mut vm = prestart.start(signals)?;
    let mut client = Client::start(&mut ssh)?;
    let status = vm.wait_for_program(&mut client, &program);
    drop(client);
    let status = status?;
    if status != 0 {
        return Ok(status);
    }
    let mut storing = Storing::new("storing what was prepared takes a moment");
    let read = format!("cat {}", preparation.result);
    let result = vm.ask(&read, &mut storing)?;
    vm.ask(preparation.finish, &mut storing)?;
    vm.stop(&mut storing)?;
    let disk = vm.run.path().join(NEW_DISK);
    store_disk(&disk, signals, || {
        storing.check();
        match signals.stop() {
            Some(_) => Err(End::Stopped),
            None => Ok(()),
        }
    })?;
    check_clean(&disk, "the new disk")?;
    (preparation.keep)(&disk, &result)?;
    Ok(0)
}

fn try_out_in_vm(setup: &Setup, plan: &Plan, script: &str, signals: &Signals) -> Result<u8, End> {
    let prestart = Prestart::new(setup, plan, Vec::new(), None, signals)?;
    let mut vm = prestart.start(signals)?;
    let mut storing = Storing::new("checking the new system takes a moment");
    vm.ask(script, &mut storing)?;
    Ok(0)
}
