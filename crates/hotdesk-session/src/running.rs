//! What other commands find out about sessions, and what is left of them.

use std::{
    path::{Path, PathBuf},
    thread::{self, sleep},
    time::Duration,
};

use anyhow::{Error, Result};
use hotdesk_control::{Answer, Answered, Failure, Request, ask};
use hotdesk_run::{State as RunState, find};
use hotdesk_running::{PREPARING, Session};
use hotdesk_usage::Usage;
use tracing::trace;

use crate::{DISK, ports::SOCKET};

/// A session that runs, and that commands can ask for something
#[derive(Debug, Clone)]
pub struct Contact {
    pub session: Session,
    pub(crate) folder: PathBuf,
}

impl Contact {
    /// Only waits for a short time.
    pub fn ask(&self, request: Request) -> Result<Answered, Failure> {
        ask(&self.folder.join(SOCKET), &self.session.id, request)
    }
}

/// Where a browser finds this port of a session. Browsers know without asking anybody that the name means this computer,
/// and keep the cookies of each name apart. Nobody else looks at the name.
pub fn url(name: &str, port: u16) -> String {
    format!("http://{name}.localhost:{port}")
}

/// The name of the session that uses this port of the host
pub fn owner(sessions: &[Contact], port: u16) -> Option<String> {
    let ports = ports(sessions);
    let uses = |ports: &Result<Vec<_>, _>| {
        let mut ports = ports.iter().flatten();
        ports.any(|one: &hotdesk_control::Port| one.host == port)
    };
    let found = sessions.iter().zip(&ports).find(|(_, ports)| uses(ports));
    found.map(|(contact, _)| contact.session.name.clone())
}

/// The ports of each of these sessions. One that does not answer takes a while, but only once.
pub fn ports(sessions: &[Contact]) -> Vec<Result<Vec<hotdesk_control::Port>, Failure>> {
    let ask = |contact: &Contact| match contact.ask(Request::Ports)?.answer {
        Answer::Ports(ports) => Ok(ports),
        _ => Err(Failure::OtherVersion),
    };
    thread::scope(|scope| {
        let threads: Vec<_> = sessions
            .iter()
            .map(|contact| scope.spawn(move || ask(contact)))
            .collect();
        let ports = threads.into_iter().map(thread::ScopedJoinHandle::join);
        ports
            .map(|ports| ports.unwrap_or(Err(Failure::Silent)))
            .collect()
    })
}

/// How much of the host the VM of each of these sessions uses. No session is asked, so this also works for one that does not
/// answer, and for those of older versions. Takes a moment.
pub fn usage(sessions: &[Contact]) -> Vec<Usage> {
    let vms: Vec<_> = sessions
        .iter()
        .map(|Contact { folder, .. }| hotdesk_usage::Vm {
            process: hotdesk_run::vm_id(folder),
            disk: folder.join(DISK),
        })
        .collect();
    hotdesk_usage::measure(&vms)
}

/// The folder with those of all VMs that run
pub fn runs(cache: &Path) -> PathBuf {
    cache.join("runs")
}

/// Ends the VMs of sessions that have crashed. Without this, they could still write to a folder of the host. Fails if one
/// of them may still run.
pub fn end_dead(cache: &Path) -> Result<()> {
    hotdesk_run::end_dead(&runs(cache), &|| false)
}

/// All sessions that run now, the oldest one first
#[derive(Debug)]
pub struct Running {
    pub sessions: Vec<Contact>,
    /// Folders of runs that cannot be read. There could be more sessions.
    pub errors: Vec<Error>,
}

/// `cache` is the folder for everything that hotdesk stores. No other hotdesk has to wait for this.
pub fn running(cache: &Path) -> Running {
    let seen = find(&runs(cache));
    let alive = seen.runs.into_iter();
    let alive = alive.filter(|run| run.state == RunState::Alive);
    let contact = |run: hotdesk_run::Found| {
        Some(Contact {
            session: Session::read(&run.description?)?,
            folder: run.folder,
        })
    };
    let mut sessions: Vec<_> = alive.filter_map(contact).collect();
    sessions.sort_by(|a, b| a.session.order().cmp(&b.session.order()));
    trace!("{} sessions run with {}", sessions.len(), cache.display());
    Running {
        sessions,
        errors: seen.errors,
    }
}

/// What the user may not expect of a session. It is missing if nobody knows which one it is.
#[derive(Debug, PartialEq, Eq)]
pub enum Oddity {
    /// Its hotdesk is gone, but its VM still runs. The next start ends it.
    OnlyVm(Option<Session>),
    /// Its hotdesk is gone, but the system cannot end the process of its VM, which has this ID. Its files stay as long,
    /// in this folder.
    Stuck(Option<Session>, u32, PathBuf),
    /// Its hotdesk and its VM are gone, but the system has not let go of the disks in this folder.
    InUse(Option<Session>, PathBuf),
    /// Its hotdesk is gone, and only files are left. The next start deletes them.
    OnlyFiles(Option<Session>),
    /// It runs, but [`running`] does not contain it.
    Unknown,
    /// A folder that may belong to a session cannot be read, for this reason.
    Unreadable(String),
}

/// Creating or deleting a run takes less than this.
const RUN_CHANGE: Duration = Duration::from_millis(200);

/// Changes nothing, and no other hotdesk has to wait for it.
pub fn oddities(cache: &Path) -> Vec<Oddity> {
    lasting_oddities(cache, || sleep(RUN_CHANGE))
}

fn lasting_oddities(cache: &Path, wait: impl FnOnce()) -> Vec<Oddity> {
    let mut found = look_for_oddities(cache);
    if !found.is_empty() {
        // Whatever is just being created or deleted looks odd for a moment.
        wait();
        let still = look_for_oddities(cache);
        found.retain(|oddity| still.contains(oddity));
    }
    found.into_iter().map(|(_, oddity)| oddity).collect()
}

/// Each with the folder of its run, if that can be read
fn look_for_oddities(cache: &Path) -> Vec<(Option<PathBuf>, Oddity)> {
    let seen = find(&runs(cache));
    let errors = seen.errors.into_iter();
    let unreadable = errors.map(|error| (None, Oddity::Unreadable(format!("{error:#}"))));
    let odd = seen.runs.into_iter().filter_map(|run| {
        let description = run.description.as_deref();
        let session = description.and_then(Session::read);
        let oddity = match run.state {
            RunState::OnlyVm => Oddity::OnlyVm(session),
            RunState::Stuck(pid) => Oddity::Stuck(session, pid, run.folder.clone()),
            RunState::InUse => Oddity::InUse(session, run.folder.clone()),
            RunState::Dead => Oddity::OnlyFiles(session),
            RunState::Alive if session.is_some() || description == Some(PREPARING) => return None,
            RunState::Alive => Oddity::Unknown,
        };
        Some((Some(run.folder), oddity))
    });
    odd.chain(unreadable).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};

    #[test]
    fn a_session_that_just_starts_is_not_odd() {
        let cache = tempfile::tempdir().unwrap();
        let folder = runs(cache.path()).join("1");
        fs::create_dir_all(&folder).unwrap();
        let lock = File::create(folder.join("lock")).unwrap();
        lock.lock().unwrap();
        assert_eq!(lasting_oddities(cache.path(), || {}), [Oddity::Unknown]);
        let describe = || fs::write(folder.join("session.json"), PREPARING).unwrap();
        assert_eq!(lasting_oddities(cache.path(), describe), []);

        // The same for one that has just ended
        // Otherwise, a process that another test is just starting could still hold it for a moment.
        lock.unlock().unwrap();
        assert_eq!(
            lasting_oddities(cache.path(), || {}),
            [Oddity::OnlyFiles(None)]
        );
        let remove = || fs::remove_dir_all(&folder).unwrap();
        assert_eq!(lasting_oddities(cache.path(), remove), []);
    }
}
