//! Gives a session the dev shell of its project. Prepares it first if nothing fits.

use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};

use anyhow::{Context, Result, anyhow, bail};
use hotdesk_accepted::{ago, now};
use hotdesk_dev_shell::{
    Choice, Copying, Described, Flake, Found, Origin, RESULT, Shell, many_files, unknown,
};
use hotdesk_disk::free_space;
use hotdesk_folders::real;
use hotdesk_notice::{notice, printable};
use hotdesk_prepared::{Entry, Prepared};
use hotdesk_rules::{Plan, Rule};
use hotdesk_session::{Outcome, Preparation, Programs, Setup, Signals, prepare};
use hotdesk_shell_disk::{FINISH, NEW_SERIAL, SERIAL, store};
use hotdesk_ssh::quote;
use hotdesk_stored::{InUse, Owner};
use tracing::{debug, info};

use crate::{accept::short, settings::Settings};

/// Evaluating a flake alone can need more than a session has.
const MEMORY_MIB: u64 = 4096;

/// With less, an error is probably a consequence of that.
const LOW_SPACE: u64 = 1 << 30;

pub const WITHOUT: &str = "'--dev-shell none' starts without the dev shell";

const DELETED: &str = "the prepared dev shell was deleted. Please try again";

/// What a session gets. Nothing if it only has the system.
#[derive(Default)]
pub struct DevShell {
    pub disk: Option<Programs>,
    /// What a session needs for the disk. The rules of the agent have to come after these, because its package covers those
    /// of the dev shell.
    pub rules: Vec<Rule>,
    /// Paths of its programs in the VM
    pub programs: Vec<String>,
    /// As long as this exists, nobody deletes the shell as unused.
    _in_use: Option<InUse>,
}

/// What the user wants.
pub struct Wish<'a> {
    pub choice: &'a Choice,
    /// Prepare it again, also if what was prepared earlier fits.
    pub refresh: bool,
    /// Whether an earlier one does if the shell has changed
    pub is_manual: bool,
    pub project: &'a Path,
    /// What Nix gets from the user
    pub nix: &'a [Rule],
    /// Returns a folder without links, or fails if a VM must not see it.
    pub check: &'a dyn Fn(&Path) -> Result<PathBuf>,
}

/// Deletes what is no longer needed.
pub fn clean(cache: &Path) -> Result<()> {
    hotdesk_shell_disk::clean(cache, &hotdesk_dev_shell::wanted)
}

/// Whether the session probably gets one. Only [`get`] knows for sure, and says what is wrong.
pub fn is_expected(wish: &Wish, settings: &Settings) -> bool {
    let found = find(wish, settings);
    matches!(found, Ok(Found::Flake(_)))
}

fn find(wish: &Wish, settings: &Settings) -> Result<Found> {
    let Wish {
        choice,
        project,
        check,
        ..
    } = wish;
    hotdesk_dev_shell::find(choice, project, &settings.home, &settings.git, check)
}

/// Where the dev shell comes from, if the user has chosen the address of a flake. Nothing if that is not fixed yet.
pub fn origin(choice: &Choice, cache: &Path) -> Result<Option<Origin>> {
    let Choice::Remote { address, .. } = choice else {
        return Ok(None);
    };
    match Prepared::existing(&store(cache), &Owner::Address(address.clone())) {
        Some(prepared) => stored_origin(&prepared),
        None => Ok(None),
    }
}

fn stored_origin(prepared: &Prepared) -> Result<Option<Origin>> {
    let origin = prepared.origin()?.map(|origin| Origin::read(&origin));
    origin
        .transpose()
        .context("cannot find out from which commit the dev shell comes. --refresh-dev-shell uses the newest one")
}

/// The command that deletes all shells of the flake. It works in every folder, because the flake can be outside the project.
fn deletion(owner: &Owner) -> String {
    let place = match owner {
        Owner::Address(address) => OsStr::new(address),
        owner => owner.project().map_or(OsStr::new("."), Path::as_os_str),
    };
    let place = quote(place);
    let place = printable(&place.to_string_lossy());
    format!("hotdesk storage delete --only dev-shells --project {place}")
}

/// For a VM that shows it
fn programs(disk: PathBuf) -> Programs {
    Programs {
        serial: SERIAL,
        disk,
    }
}

/// `setup` describes the session. The VM that prepares a shell is a similar one, but gets nothing of
/// what the session gets. Returns the signal if one has asked hotdesk to end.
pub fn get(
    wish: &Wish,
    settings: &Settings,
    setup: &Setup,
    signals: &Signals,
) -> Result<Result<DevShell, i32>> {
    let found = find(wish, settings).inspect_err(|_| {
        // Somebody who has asked for a shell knows how to do without.
        if *wish.choice == Choice::Project {
            notice(WITHOUT);
        }
    })?;
    let flake = match found {
        Found::Nothing => return Ok(Ok(DevShell::default())),
        Found::Unknown(flake) => {
            notice(unknown(&flake));
            return Ok(Ok(DevShell::default()));
        }
        Found::Flake(flake) => flake,
    };
    let prepared = Prepared::open(&store(&setup.cache), &flake.owner)?;

    let result = find_or_prepare(wish, &flake, &prepared, settings, setup, signals);
    if let Some(signal) = signals.stop() {
        // Errors are only a consequence.
        return Ok(Err(signal));
    }
    let (entry, shell) = result?;
    match (shell.name, entry.disk()) {
        (Some(_), Some(disk)) => Ok(Ok(DevShell {
            _in_use: Some(entry.hold().context(DELETED)?),
            disk: Some(programs(disk)),
            rules: hotdesk_dev_shell::session_rules(&deletion(&flake.owner)).into(),
            programs: shell.programs,
        })),
        (Some(_), None) => bail!(DELETED),
        (None, _) if *wish.choice == Choice::Project => Ok(Ok(DevShell::default())),
        (None, _) => bail!("there is no dev shell in the flake {}", flake.place),
    }
}

fn find_or_prepare(
    wish: &Wish,
    flake: &Flake,
    prepared: &Prepared,
    settings: &Settings,
    setup: &Setup,
    signals: &Signals,
) -> Result<(Entry, Shell)> {
    let stopped = || signals.stop().is_some();
    if wish.refresh {
        debug!("no dev shell from before is used, because the user wants a new one");
    }
    if !wish.refresh
        && let Some(found) = fitting(prepared, flake, &stopped)?
    {
        return Ok(found);
    }
    if wish.is_manual
        && !wish.refresh
        && let Some((entry, shell, place)) = earlier(prepared, flake)?
    {
        let place = short(Path::new(&place), &real(&settings.home));
        notice(changed(&entry, &place));
        return Ok((entry, shell));
    }
    let waiting = || notice("waiting for another hotdesk, which prepares a dev shell here");
    let lock = prepared.lock(&waiting, &stopped)?;
    // The other one may have prepared the same.
    if !wish.refresh
        && let Some(found) = fitting(prepared, flake, &stopped)?
    {
        return Ok(found);
    }
    let earlier = Earlier {
        entries: prepared.entries()?,
        origin: match stored_origin(prepared) {
            Err(_) if wish.refresh => None,
            origin => origin?,
        },
    };
    prepare_shell(
        wish,
        flake,
        &settings.mke2fs,
        setup,
        &lock,
        &earlier,
        signals,
    )
    .with_context(|| {
        if !stopped() {
            if let Some(origin) = earlier.origin.as_ref().filter(|_| !wish.refresh) {
                notice(format!(
                    "this was {origin}. If the server does not have it any more, --refresh-dev-shell uses the newest one"
                ));
            }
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

/// The result that was used last among those that fit.
fn fitting(
    prepared: &Prepared,
    flake: &Flake,
    stopped: &dyn Fn() -> bool,
) -> Result<Option<(Entry, Shell)>> {
    let origin = stored_origin(prepared)?;
    for entry in prepared.entries()? {
        if let Some(shell) = flake.fits(&entry.info, origin.as_ref(), stopped)?
            && (shell.name.is_none() || entry.disk().is_some())
            // It may have been deleted at this moment.
            && entry.touch().is_ok()
        {
            debug!("using the dev shell that was prepared as {}", entry.name());
            return Ok(Some((entry, shell)));
        }
    }
    Ok(None)
}

/// The version of the shell that was used last, and where it was prepared
fn earlier(prepared: &Prepared, flake: &Flake) -> Result<Option<(Entry, Shell, String)>> {
    for entry in prepared.entries()? {
        if let Some((shell, place)) = flake.earlier(&entry.info)
            && entry.disk().is_some()
            // It may have been deleted at this moment.
            && entry.touch().is_ok()
        {
            info!("the dev shell has changed, but the user updates it by hand");
            return Ok(Some((entry, shell, place)));
        }
    }
    Ok(None)
}

fn changed(entry: &Entry, place: &str) -> String {
    let stored = entry
        .stored()
        .and_then(|time| time.duration_since(SystemTime::UNIX_EPOCH).ok());
    let ago = stored
        .and_then(|time| ago(time.as_secs(), now()))
        .map_or_else(String::new, |ago| format!(" {ago}"));
    format!(
        "the dev shell has changed. This session uses the one that was prepared{ago} in {place}. The same command with \
         --refresh-dev-shell updates it"
    )
}

/// The disk whose packages can be used again: that of the same shell, or of another one of the project, if possible the
/// one that was used last.
fn reusable(flake: &Flake, earlier: &[Entry]) -> Option<PathBuf> {
    let same = earlier
        .iter()
        .filter(|entry| flake.is_same_shell(&entry.info));
    same.chain(earlier).find_map(Entry::disk)
}

/// A VM like that of the session, which gets nothing that belongs to the session. `earlier` is the disk of an earlier
/// shell.
fn preparing<'a>(
    session: &Setup<'a>,
    command: Vec<OsString>,
    plan: &'a Plan,
    earlier: Option<PathBuf>,
) -> Setup<'a> {
    Setup {
        newcomer: None,
        memory_mib: session.memory_mib.max(MEMORY_MIB),
        command,
        current: PathBuf::new(),
        plan,
        programs: earlier.map(programs).into_iter().collect(),
        question: None,
        ports: Vec::new(),
        // The project's code runs before the session, and nobody would notice what it does there.
        caches: None,
        ..session.clone()
    }
}

/// What is stored before a shell is prepared
struct Earlier {
    entries: Vec<Entry>,
    origin: Option<Origin>,
}

fn prepare_shell(
    wish: &Wish,
    flake: &Flake,
    mke2fs: &Path,
    session: &Setup,
    lock: &hotdesk_prepared::Preparing,
    earlier: &Earlier,
    signals: &Signals,
) -> Result<(Entry, Shell)> {
    info!("preparing the dev shell");
    let start = Instant::now();
    notice(format!(
        "preparing the dev shell of {} in a VM of its own. This can take minutes, but is only \
         repeated when the shell changes",
        printable(&flake.place)
    ));
    let copy = fs::canonicalize(lock.work()?)?;
    let stopped = || signals.stop().is_some();
    let left_out = flake.copy_to(
        &copy,
        &Copying {
            stopped: &stopped,
            large: &|folder| {
                notice(format!(
                    "{} is not in Git, so all of it belongs to the flake. Copying it can take long",
                    folder.display()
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

    let reused = reusable(flake, &earlier.entries);
    let wanted = earlier.origin.as_ref().filter(|_| !wish.refresh);
    let mut rules = [&flake.rules(copy.clone()), wish.nix].concat();
    if reused.is_some() {
        rules.push(hotdesk_shell_disk::show(&deletion(&flake.owner)));
    }
    let plan = Plan::new(rules)?;
    let setup = preparing(session, flake.command(wanted), &plan, reused);
    let saved = std::cell::Cell::new(None);
    let outcome = prepare(
        &setup,
        &Preparation {
            serial: NEW_SERIAL,
            create: &|disk| hotdesk_shell_disk::create(disk, mke2fs),
            result: RESULT,
            log: None,
            finish: FINISH,
            keep: &|disk, result| {
                let Described {
                    info,
                    shell,
                    origin,
                } = flake.describe(&copy, wanted, result, &stopped)?;
                if let Some(count) = many_files(&info) {
                    notice(format!(
                        "{count} files of the project decide about its dev shell, so that it is \
                         prepared again after most changes. A flake with a folder of its own avoids \
                         that"
                    ));
                }
                if let Some(origin) = &origin {
                    // Until the result is stored too, the next session prepares it again from this commit.
                    lock.set_origin(&origin.write()?)?;
                    notice(origin.news(&flake.place, earlier.origin.as_ref()));
                }
                let entry = lock.save(shell.name.is_some().then_some(disk), &info)?;
                saved.set(Some((entry, shell, origin)));
                Ok(())
            },
        },
        signals,
    )?;
    match outcome {
        Outcome::Exited(0) => {}
        Outcome::Exited(status) => {
            info!("the dev shell could not be prepared: status {status}");
            return Err(anyhow!("it has failed with status {status}, see above"));
        }
        Outcome::Stopped(_) => bail!("interrupted"),
    }
    let (entry, shell, origin) = saved
        .take()
        .context("the VM has not finished preparing it")?;
    info!("the dev shell is ready after {:.1?}", start.elapsed());
    // They describe the same, and this one is newer.
    for old in &earlier.entries {
        if flake.fits(&old.info, origin.as_ref(), &stopped)?.is_some() {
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
    fn the_command_that_deletes_a_shell_names_its_flake() {
        let command = "hotdesk storage delete --only dev-shells --project";
        for (owner, place) in [
            (Owner::Project("/my shells".into()), "'/my shells'"),
            (
                Owner::Address("github:a/b?dir=c".into()),
                "'github:a/b?dir=c'",
            ),
        ] {
            assert_eq!(deletion(&owner), format!("{command} {place}"));
        }
    }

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
        let backend = hotdesk_backend::new(|name| name.into());
        let session = Setup {
            editor: None,
            newcomer: Some(hotdesk_running::Newcomer {
                name: None,
                project: "/project".into(),
                runs: "claude".to_owned(),
                system: String::new(),
                log: None,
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
            system: None,
            reach: hotdesk_session::Reach::Everything,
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
        let setup = preparing(&session, vec!["prepare".into()], &plan, None);
        assert!(setup.newcomer.is_none());
        assert!(setup.caches.is_none());
        assert_eq!(setup.programs, []);
        assert_eq!(setup.ports, [] as [u16; 0]);
        assert_eq!(setup.plan.caches, []);
        assert_eq!(setup.command, ["prepare"]);
        let setup = preparing(&session, Vec::new(), &plan, Some("/earlier".into()));
        assert_eq!(setup.programs, [programs("/earlier".into())]);
    }
}
