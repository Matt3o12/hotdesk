//! Shares out the files that this process may have open. Every connection of the VM needs some.

use hotdesk_relay::FILES_PER_CLIENT;
use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

/// For everything besides connections, such as commands, the disks at the end of the session, and shared folders
const OTHER: usize = 400;

/// Other programs in the VM that the user can run at the same time. Far more than anybody needs.
const MAX_PROGRAMS: usize = 50;

/// The connections of one of them to the VM: its own, the one for the editor, and another one that it needs for a moment,
/// for example to pass on a signal
pub const CLIENTS_PER_PROGRAM: usize = 3;

/// Also the connection to this process that keeps its place
const FILES_PER_PROGRAM: usize = 1 + CLIENTS_PER_PROGRAM * FILES_PER_CLIENT;

const PROGRAMS: usize = MAX_PROGRAMS * FILES_PER_PROGRAM;

const WANTED: usize = OTHER + PROGRAMS + hotdesk_proxy::FILES + hotdesk_ports::FILES;

/// How many files each part may have open
#[derive(Debug, PartialEq, Eq)]
pub struct Files {
    pub proxy: usize,
    pub ports: usize,
    /// How many other programs can run in the VM at the same time
    pub programs: usize,
}

impl Files {
    /// Raises the limit of this process, if necessary and possible.
    pub fn new() -> Self {
        Self::share(raise_limit(WANTED))
    }

    /// If there are too few for all, each part gets less, and none takes them away from the others.
    fn share(limit: usize) -> Self {
        let limit = limit.min(WANTED);
        let programs = (limit / 10).min(PROGRAMS) / FILES_PER_PROGRAM;
        let left = limit.saturating_sub(OTHER).max(limit / 2) - programs * FILES_PER_PROGRAM;
        let part = |wanted| left * wanted / (WANTED - OTHER - PROGRAMS);
        Self {
            proxy: part(hotdesk_proxy::FILES),
            ports: part(hotdesk_ports::FILES),
            programs,
        }
    }
}

/// Lets this process have so many open files, if it is possible. Returns how many it can have.
pub fn raise_limit(wanted: usize) -> usize {
    let wanted = wanted as u64;
    let limit = getrlimit(Resource::Nofile);
    // Without a value, there is no limit.
    let mut files = limit.current.unwrap_or(wanted);
    if files < wanted {
        let raised = limit.maximum.unwrap_or(wanted).min(wanted);
        let new = Rlimit {
            current: Some(raised),
            maximum: limit.maximum,
        };
        if setrlimit(Resource::Nofile, new).is_ok() {
            files = raised;
        }
    }
    usize::try_from(files).unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_low_limit_is_shared_out() {
        let all = Files {
            proxy: hotdesk_proxy::FILES,
            ports: hotdesk_ports::FILES,
            programs: MAX_PROGRAMS,
        };
        assert_eq!(Files::share(WANTED), all);
        assert_eq!(Files::share(usize::MAX), all);
        for limit in [256, 1024, 4096] {
            let Files {
                proxy,
                ports,
                programs,
            } = Files::share(limit);
            let all = proxy + ports + programs * FILES_PER_PROGRAM;
            assert!(all + OTHER.min(limit / 2) <= limit, "{limit}");
            // Enough for several connections of each kind
            assert!(
                proxy >= limit / 4 && ports >= limit / 20 && programs >= 3,
                "{limit}"
            );
        }
    }
}
