//! Shares out the files that this process may have open. Every connection of the VM needs some.

use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};

/// For everything besides connections, such as commands, and the disks at the end of the session
const OTHER: usize = 200;

const WANTED: usize = OTHER + hotdesk_proxy::FILES + hotdesk_ports::FILES;

/// How many files each part may have open
#[derive(Debug, PartialEq, Eq)]
pub struct Files {
    pub proxy: usize,
    pub ports: usize,
}

impl Files {
    /// Raises the limit of this process, if necessary and possible.
    pub fn new() -> Self {
        Self::share(limit())
    }

    /// If there are too few for all, both parts get less, and neither takes them away from the other.
    fn share(limit: usize) -> Self {
        let limit = limit.min(WANTED);
        let left = limit.saturating_sub(OTHER).max(limit / 2);
        let part = |wanted| left * wanted / (WANTED - OTHER);
        Self {
            proxy: part(hotdesk_proxy::FILES),
            ports: part(hotdesk_ports::FILES),
        }
    }
}

fn limit() -> usize {
    let wanted = WANTED as u64;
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
        };
        assert_eq!(Files::share(WANTED), all);
        assert_eq!(Files::share(usize::MAX), all);
        for limit in [256, 1024, 4096] {
            let Files { proxy, ports } = Files::share(limit);
            assert!(proxy + ports + OTHER.min(limit / 2) <= limit, "{limit}");
            // Enough for several connections of each kind
            assert!(proxy >= limit / 3 && ports >= limit / 20, "{limit}");
        }
    }
}
