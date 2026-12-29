use std::{
    env,
    io::stdout,
    os::fd::AsFd,
    panic,
    process::{ExitCode, abort},
    thread::Builder,
};

use anyhow::{Context, Result, anyhow, bail};
use hotdesk_virtualization::Vm;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

use crate::{channels, clock, owner};

/// macOS allows no process more than this without another configuration.
const MAX_FILES: u64 = 10_240;

pub fn main() -> ExitCode {
    end_on_panic();
    match execute() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

/// In whichever thread it happens. One that is missing could leave a VM that nobody can use, or that never ends.
pub fn end_on_panic() {
    let show = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        eprintln!("the helper that runs the VM has failed");
        show(info);
        abort();
    }));
}

fn execute() -> Result<()> {
    let mut arguments = env::args_os().skip(1);
    let task = arguments.next().unwrap_or_default();
    match task.to_str().unwrap_or_default() {
        hotdesk_mac::RUN => run(arguments),
        hotdesk_mac::CHECK => hotdesk_virtualization::check(),
        hotdesk_mac::CHECK_NESTING => hotdesk_virtualization::check_nesting(),
        hotdesk_mac::CHECK_TRANSLATOR => hotdesk_virtualization::check_translator(),
        _ => bail!("this helper is only meant to be run by hotdesk"),
    }
}

/// Returns once the VM has ended by itself. hotdesk ends it by killing this process.
fn run(arguments: impl Iterator<Item = std::ffi::OsString>) -> Result<()> {
    let machine = hotdesk_mac::read(arguments)?;
    // Before there is a VM
    owner::end_with(&machine.owner)?;
    allow_many_files();

    // The system of the VM reads the console all the time only if somebody does so here, which is hotdesk.
    let console = stdout().as_fd().try_clone_to_owned()?;
    let (doors, listeners) = channels::prepare(&machine.channels)?;
    let (vm, ended) = Vm::start(&machine, console, doors)?;
    for listener in listeners {
        listener.start(vm)?;
    }
    if let Some(port) = machine.clock_port {
        let watch = move || clock::watch(&|| clock::set(vm.connect(port)?));
        Builder::new().spawn(watch)?;
    }

    let end = ended.recv().context("nobody watches the VM any more")?;
    end.map_err(|reason| anyhow!("the VM has stopped: {reason}"))
}

/// Every connection needs some. If this fails, there can only be fewer connections.
fn allow_many_files() {
    let limit = getrlimit(Resource::Nofile);
    let wanted = limit.maximum.unwrap_or(MAX_FILES).min(MAX_FILES);
    if limit.current.is_some_and(|current| current < wanted) {
        let new = Rlimit {
            current: Some(wanted),
            maximum: limit.maximum,
        };
        let _ = setrlimit(Resource::Nofile, new);
    }
}
