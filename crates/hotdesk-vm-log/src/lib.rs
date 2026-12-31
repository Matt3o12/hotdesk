//! The log of hotdesk's programs in the VM. It goes to the journal, where `hotdesk log` finds it, and what the user wants
//! to see right away also goes to standard error.

use std::{env, os::unix::net::UnixDatagram, path::Path};

use hotdesk_events::{Lines, terminal, terminal_by_default};
use hotdesk_notice::notice;
use tracing::{Level, Metadata, Subscriber, level_filters::LevelFilter};
use tracing_subscriber::{
    Layer, layer::SubscriberExt, registry, registry::LookupSpan, util::SubscriberInitExt,
};

const JOURNAL: &str = "/run/systemd/journal/socket";

/// systemd sets this for a service whose output goes to the journal.
const IN_JOURNAL: &str = "JOURNAL_STREAM";

/// Logs everything from now on. `name` is what the journal calls the program. This never fails, because the program is
/// more important than its log.
pub fn start(name: &'static str) {
    let journal = registry().with(journal(name, Path::new(JOURNAL)));
    // A service would only write everything to the journal twice.
    let result = if env::var_os(IN_JOURNAL).is_some() {
        journal.try_init()
    } else {
        match terminal() {
            Ok(terminal) => journal.with(terminal).try_init(),
            Err(error) => {
                notice(error);
                journal.with(terminal_by_default()).try_init()
            }
        }
    };
    // Only possible if there is another log already.
    let _ = result;
}

fn journal<S: Subscriber + for<'a> LookupSpan<'a>>(
    name: &'static str,
    socket: &Path,
) -> impl Layer<S> + use<S> {
    let connect = || {
        let journal = UnixDatagram::unbound()?;
        journal.connect(socket)?;
        // The program does not wait for it.
        journal.set_nonblocking(true)?;
        std::io::Result::Ok(journal)
    };
    let journal = connect().ok();
    let send = move |metadata: &Metadata, line: &str| {
        if let Some(journal) = &journal {
            // A line has no line breaks, so it is a single field.
            let priority = priority(*metadata.level());
            let entry = format!("PRIORITY={priority}\nSYSLOG_IDENTIFIER={name}\nMESSAGE={line}\n");
            let _ = journal.send(entry.as_bytes());
        }
    };
    Lines(send).with_filter(LevelFilter::INFO)
}

/// As syslog counts them
fn priority(level: Level) -> u8 {
    match level {
        Level::ERROR => 3,
        Level::WARN => 4,
        Level::INFO => 6,
        _ => 7,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process};
    use tracing::{debug, info, subscriber::with_default, warn};

    #[test]
    fn each_message_is_an_entry() {
        let socket = env::temp_dir().join(format!("hotdesk-vm-log-{}", process::id()));
        let receiver = UnixDatagram::bind(&socket).unwrap();
        let layer = journal("test", &socket);
        fs::remove_file(&socket).unwrap();
        with_default(registry().with(layer), || {
            debug!("not this");
            info!("one\nPRIORITY=0");
            warn!("two");
        });
        let mut entry = [0; 200];
        for expected in [
            "PRIORITY=6\nSYSLOG_IDENTIFIER=test\nMESSAGE=one\\nPRIORITY=0\n",
            "PRIORITY=4\nSYSLOG_IDENTIFIER=test\nMESSAGE=two\n",
        ] {
            let size = receiver.recv(&mut entry).unwrap();
            assert_eq!(entry.get(..size).unwrap(), expected.as_bytes());
        }
        receiver.set_nonblocking(true).unwrap();
        assert!(receiver.recv(&mut entry).is_err());
    }

    #[test]
    fn it_works_without_a_journal() {
        let layer = journal("test", Path::new("/missing"));
        with_default(registry().with(layer), || info!("lost"));
    }
}
