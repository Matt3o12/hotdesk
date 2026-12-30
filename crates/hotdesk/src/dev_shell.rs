//! Gives a session the dev shell of its project. Prepares it first if nothing fits.

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use hotdesk_dev_shell::{
    Choice, Copying, FINISH, Flake, Found, RESULT, Shell, find, many_files, unknown,
};
use hotdesk_notice::notice;
use hotdesk_prepared::{Entry, Prepared, Store};
use hotdesk_rules::{Plan, Rule};
use hotdesk_session::{Outcome, Preparation, Setup, Signals, prepare, system};
use rustix::fs::statvfs;

/// Evaluating a flake alone can need more than a session has.
const MEMORY_MIB: u64 = 4096;

/// With less, an error is probably a consequence of that.
const LOW_SPACE: u64 = 1 << 30;

/// Branches and worktrees can need different ones.
const MAX_KEPT: usize = 4;
const UNUSED: Duration = Duration::from_hours(7 * 24);

pub const WITHOUT: &str = "'--dev-shell none' starts without the dev shell";

pub enum DevShell {
    /// Only the system
    Plain,
    Ready {
        disk: PathBuf,
        programs: Vec<String>,
    },
    /// A signal has asked hotdesk to end.
    Stopped(i32),
}

/// What the user wants.
pub struct Wish<'a> {
    pub choice: &'a Choice,
    /// Do not use what was prepared earlier.
    pub refresh: bool,
    pub project: &'a Path,
    /// What Nix gets from the user
    pub nix: &'a [Rule],
    /// Returns a folder without links, or fails if a VM must not see it.
    pub check: &'a dyn Fn(&Path) -> Result<PathBuf>,
}

/// Deletes what is no longer needed.
pub fn clean(cache: &Path) -> Result<()> {
    hotdesk_prepared::clean(&store(cache), &|entries| {
        let entries = entries.iter().enumerate();
        entries
            .filter(|(position, entry)| *position >= MAX_KEPT || entry.unused() > UNUSED)
            .map(|(_, entry)| entry)
            .collect()
    })
}

/// Whether the session probably gets one. Only [`get`] knows for sure, and says what is wrong.
pub fn is_expected(wish: &Wish, home: &Path, git: &hotdesk_repository::Git) -> bool {
    let found = find(wish.choice, wish.project, home, git, wish.check);
    matches!(found, Ok(Found::Flake(_)))
}

fn store(cache: &Path) -> Store {
    Store {
        folder: cache.join("dev-shells"),
        version: 1,
        info: "info",
        disk: "root.img",
    }
}

/// `setup` describes the session. The VM that prepares a shell is a similar one, but gets nothing of
/// what the session gets.
pub fn get(
    wish: &Wish,
    home: &Path,
    git: &hotdesk_repository::Git,
    setup: &Setup,
    signals: &Signals,
) -> Result<DevShell> {
    let found = find(wish.choice, wish.project, home, git, wish.check).inspect_err(|_| {
        // Somebody who has asked for a shell knows how to do without.
        if *wish.choice == Choice::Project {
            notice(WITHOUT);
        }
    })?;
    let flake = match found {
        Found::Nothing => return Ok(DevShell::Plain),
        Found::Unknown(flake) => {
            notice(unknown(&flake));
            return Ok(DevShell::Plain);
        }
        Found::Flake(flake) => flake,
    };
    let system = system(&setup.cache, &setup.image, &setup.tools)?;
    let prepared = Prepared::open(&store(&setup.cache), &flake.project)?;

    let result = find_or_prepare(wish, &flake, &system, &prepared, setup, signals);
    if let Some(signal) = signals.stop() {
        // Errors are only a consequence.
        return Ok(DevShell::Stopped(signal));
    }
    let (entry, shell) = result?;
    match (shell.name, entry.disk()) {
        (Some(_), Some(disk)) => Ok(DevShell::Ready {
            disk,
            programs: shell.programs,
        }),
        (Some(_), None) => bail!("the prepared dev shell was deleted. Please try again"),
        (None, _) if *wish.choice == Choice::Project => Ok(DevShell::Plain),
        (None, _) => bail!("the flake in {} has no dev shell", flake.folder.display()),
    }
}

fn find_or_prepare(
    wish: &Wish,
    flake: &Flake,
    system: &str,
    prepared: &Prepared,
    setup: &Setup,
    signals: &Signals,
) -> Result<(Entry, Shell)> {
    let stopped = || signals.stop().is_some();
    if !wish.refresh
        && let Some(found) = fitting(prepared, flake, system, &stopped)?
    {
        return Ok(found);
    }
    let waiting = || notice("waiting for another hotdesk, which prepares a dev shell here");
    let lock = prepared.lock(&waiting, &stopped)?;
    // The other one may have prepared the same.
    if !wish.refresh
        && let Some(found) = fitting(prepared, flake, system, &stopped)?
    {
        return Ok(found);
    }
    let earlier = prepared.entries()?;
    prepare_shell(wish, flake, system, setup, &lock, &earlier, signals).with_context(|| {
        if !stopped() {
            if free_space(&setup.cache).is_ok_and(|space| space < LOW_SPACE) {
                notice(format!(
                    "there is almost no space left for {}",
                    setup.cache.display()
                ));
            }
            notice(WITHOUT);
        }
        "cannot prepare the dev shell"
    })
}

/// In bytes, for the user
pub fn free_space(folder: &Path) -> io::Result<u64> {
    let stat = statvfs(folder)?;
    Ok(stat.f_bavail * stat.f_frsize)
}

/// The result that was used last among those that fit.
fn fitting(
    prepared: &Prepared,
    flake: &Flake,
    system: &str,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<(Entry, Shell)>> {
    for entry in prepared.entries()? {
        if let Some(shell) = flake.fits(&entry.info, system, stopped)?
            && (shell.name.is_none() || entry.disk().is_some())
            // It may have been deleted at this moment.
            && entry.touch().is_ok()
        {
            return Ok(Some((entry, shell)));
        }
    }
    Ok(None)
}

/// A VM like that of the session, which gets nothing that belongs to the session.
fn preparing<'a>(session: &Setup<'a>, command: Vec<OsString>, plan: &'a Plan) -> Setup<'a> {
    Setup {
        newcomer: None,
        prepared: None,
        memory_mib: session.memory_mib.max(MEMORY_MIB),
        command,
        current: PathBuf::new(),
        plan,
        programs: Vec::new(),
        question: None,
        ports: Vec::new(),
        // The project's code runs before the session, and nobody would notice what it does there.
        caches: None,
        ..session.clone()
    }
}

fn prepare_shell(
    wish: &Wish,
    flake: &Flake,
    system: &str,
    session: &Setup,
    lock: &hotdesk_prepared::Preparing,
    earlier: &[Entry],
    signals: &Signals,
) -> Result<(Entry, Shell)> {
    notice(format!(
        "preparing the dev shell of {} in a VM of its own. This can take minutes, but is only \
         repeated when the shell changes",
        flake.folder.display()
    ));
    let copy = fs::canonicalize(lock.work()?)?;
    let stopped = || signals.stop().is_some();
    let left_out = flake.copy_to(
        &copy,
        &Copying {
            stopped: &stopped,
            large: &|| {
                notice(format!(
                    "{} is not in Git, so all of it belongs to the flake. Copying it can take long",
                    flake.project.display()
                ));
            },
        },
    )?;
    if left_out > 0 {
        notice(format!(
            "{left_out} files of the flake are left out, because the names of others only differ in \
             upper and lower case"
        ));
    }

    let plan = Plan::new([&flake.rules(copy.clone()), wish.nix].concat())?;
    let setup = preparing(session, flake.command(), &plan);
    let saved = std::cell::Cell::new(None);
    let outcome = prepare(
        &setup,
        &Preparation {
            // Somebody who wants a new one may not trust the old one.
            other_disk: earlier
                .iter()
                .filter(|_| !wish.refresh)
                .find_map(Entry::disk),
            result: RESULT,
            finish: FINISH,
            keep: &|disk, result| {
                let (info, shell) = flake.describe(&copy, result, system, &stopped)?;
                if let Some(count) = many_files(&info) {
                    notice(format!(
                        "{count} files of the project decide about its dev shell, so that it is \
                         prepared again after most changes. A flake with a folder of its own avoids \
                         that"
                    ));
                }
                let entry = lock.save(shell.name.is_some().then_some(disk), &info)?;
                saved.set(Some((entry, shell)));
                Ok(())
            },
        },
        signals,
    )?;
    match outcome {
        Outcome::Exited(0) => {}
        Outcome::Exited(status) => {
            return Err(anyhow!("it has failed with status {status}, see above"));
        }
        Outcome::Stopped(_) => bail!("interrupted"),
    }
    let (entry, shell) = saved
        .take()
        .context("the VM has not finished preparing it")?;
    // They describe the same, and this one is newer.
    for old in earlier {
        if flake.fits(&old.info, system, &stopped)?.is_some() {
            old.delete()?;
        }
    }
    Ok((entry, shell))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_session::{Caches, Tools};

    #[test]
    fn the_vm_that_prepares_a_shell_has_no_caches() {
        let session = Plan::new(vec![Rule::Cache(hotdesk_rules::Cache {
            name: "a".into(),
            key: ":repo".into(),
            target: "/home/agent/.a".into(),
            within: "/home/agent".into(),
            extension: None,
            file: None,
        })])
        .unwrap();
        let backend = crate::backend::new(|name| name.into());
        let session = Setup {
            newcomer: Some(hotdesk_running::Newcomer {
                name: None,
                project: "/project".into(),
                runs: "claude".to_owned(),
            }),
            backend: &backend,
            tools: Tools {
                ssh: "ssh".into(),
                connect: "connect".into(),
                resize2fs: "resize2fs".into(),
                clipboard: None,
            },
            cache: "/cache".into(),
            kernel: "/kernel".into(),
            image: "/image".into(),
            prepared: Some("/disk".into()),
            cpus: 1,
            nested: false,
            translator: None,
            memory_mib: 1,
            command: vec!["claude".into()],
            current: "/project".into(),
            plan: &session,
            shared_variables: Vec::new(),
            programs: vec![hotdesk_session::Programs {
                serial: "agent",
                disk: "/agent".into(),
            }],
            question: None,
            allowed: Vec::new(),
            delay: std::time::Duration::ZERO,
            ports: vec![3000],
            caches: Some(Caches {
                open: &|_, _| bail!("this is only for the session"),
                keep: &|_, _| bail!("this is only for the session"),
            }),
        };
        let plan = Plan::default();
        let setup = preparing(&session, vec!["prepare".into()], &plan);
        assert!(setup.newcomer.is_none());
        assert!(setup.caches.is_none());
        assert_eq!(setup.programs, []);
        assert_eq!(setup.ports, [] as [u16; 0]);
        assert_eq!(setup.plan.caches, []);
        assert_eq!(setup.prepared, None);
        assert_eq!(setup.command, ["prepare"]);
    }
}
