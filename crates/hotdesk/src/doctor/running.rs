//! Looks for sessions that have not ended as they should.

use std::path::Path;

use hotdesk_notice::printable;
use hotdesk_running::Session;
use hotdesk_session::{Oddity, oddities};

use super::{Report, Status};

/// Mentions what the list of the sessions does not show.
pub fn check(cache: &Path, report: &mut Report) {
    let name = |session: Option<Session>| match session {
        // Line breaks would look like the text of doctor itself.
        Some(Session { name, project, .. }) => {
            printable(&format!("the session '{name}' in {project}"))
        }
        None => "a session".to_owned(),
    };
    for oddity in oddities(cache) {
        let (status, text) = match oddity {
            Oddity::OnlyVm(session) => (
                Status::Warning,
                format!(
                    "the hotdesk of {} was killed or has crashed, but its VM still runs and uses memory. The next start \
                     of any session ends it",
                    name(session)
                ),
            ),
            Oddity::Stuck(session, pid, folder) => (
                Status::Warning,
                format!(
                    "the VM of {} was killed, but the system cannot end its process {pid}, which can still use memory. \
                     Once it is gone, the next start of any session deletes its files. If it stays, only a restart of \
                     the computer helps. If {pid} is another program by now, which can happen after a restart, you can \
                     delete {} yourself",
                    name(session),
                    printable(&folder.display().to_string())
                ),
            ),
            Oddity::InUse(session, folder) => (
                Status::Warning,
                format!(
                    "the VM of {} has ended, but the system still uses its disks in {}, and it can still use memory. Once \
                     the disks are free, the next start of any session deletes the folder. If it stays like this, only a \
                     restart of the computer helps",
                    name(session),
                    printable(&folder.display().to_string())
                ),
            ),
            Oddity::OnlyFiles(session) => (
                Status::Info,
                format!(
                    "the hotdesk of {} was killed or has crashed, and left files behind. The next start of any session \
                     deletes them",
                    name(session)
                ),
            ),
            Oddity::Unknown => (
                Status::Info,
                "a session runs that 'hotdesk list' cannot show, probably of another version of hotdesk".to_owned(),
            ),
            Oddity::Unreadable(reason) => (
                Status::Warning,
                format!("{reason}. Sessions there are not shown, and nothing cleans up after them"),
            ),
        };
        report.add(status, "sessions", text);
    }
}
