//! How large a VM is if the user does not say it.

use std::num::NonZeroU32;

use crate::{Config, Memory, Source};

/// What the computer has that runs the VMs
#[derive(Debug, Clone, Copy)]
pub struct Host {
    pub cpus: NonZeroU32,
    /// Nothing if it cannot be found out
    pub memory_mib: Option<u64>,
}

/// Several VMs can use the same CPUs of the host, but the host itself needs some to stay usable.
const FREE_CPUS: u32 = 2;

/// Even a small computer can spare as many, because nothing uses them all the time.
const MIN_CPUS: u32 = 2;

/// Each CPU can run a step of a build, and every step needs memory.
const MIB_PER_CPU: u64 = 512;

/// The defaults for a VM on this host. `memory` is what the user has chosen, if they have.
fn default_size(host: Host, memory: Option<Memory>) -> (Memory, NonZeroU32) {
    let memory = memory.unwrap_or_else(|| {
        // VMs cannot share memory, so one alone must not get too much of it.
        let half = host.memory_mib.and_then(|all| Memory::from_mib(all / 2));
        half.map_or(Memory::DEFAULT, |half| half.min(Memory::DEFAULT))
    });
    let enough = u32::try_from(memory.mib() / MIB_PER_CPU).unwrap_or(u32::MAX);
    let cpus = host.cpus.get().saturating_sub(FREE_CPUS).min(enough);
    let cpus = NonZeroU32::new(cpus.max(MIN_CPUS)).map_or(host.cpus, |cpus| cpus.min(host.cpus));
    (memory, cpus)
}

impl Config {
    /// Gives the VM a size that fits to the host, as far as no source has set one. Only right once all sources are applied,
    /// because the CPUs follow from the memory.
    pub fn fit_to(&mut self, host: Host) {
        let chosen = (self.memory.source != Source::Default).then_some(self.memory.value);
        let (memory, cpus) = default_size(host, chosen);
        self.memory.value = memory;
        if self.cpus.source == Source::Default {
            self.cpus.value = cpus;
            if chosen.is_some() {
                self.cpus.source = Source::DefaultFor("memory");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Layer;

    fn host(cpus: u32, memory_mib: impl Into<Option<u64>>) -> Host {
        Host {
            cpus: cpus.try_into().unwrap(),
            memory_mib: memory_mib.into(),
        }
    }

    #[test]
    fn the_size_follows_from_the_host() {
        for (cpus, gib, expected) in [
            // Small ones
            (1, 1, ("512M", 1)),
            (1, 4, ("2G", 1)),
            (2, 4, ("2G", 2)),
            (4, 4, ("2G", 2)),
            (8, 4, ("2G", 4)),
            (4, 8, ("4G", 2)),
            (4, 16, ("4G", 2)),
            (6, 16, ("4G", 4)),
            (10, 16, ("4G", 8)),
            (18, 64, ("4G", 8)),
            (128, 512, ("4G", 8)),
        ] {
            let (memory, count) = default_size(host(cpus, gib << 10), None);
            let found = (memory.to_string(), count.get());
            assert_eq!(found, (expected.0.to_owned(), expected.1), "{cpus} {gib}");
        }
        // Linux keeps some for itself.
        let (memory, cpus) = default_size(host(4, 3911), None);
        assert_eq!((memory.mib(), cpus.get()), (1955, 2));
        let (memory, _) = default_size(host(4, None), None);
        assert_eq!(memory, Memory::DEFAULT);
    }

    #[test]
    fn more_memory_allows_more_cpus() {
        for (memory, on_large, on_small) in [
            ("128M", 2, 1),
            ("1G", 2, 1),
            ("3G", 6, 1),
            ("8G", 16, 1),
            ("32G", 16, 1),
        ] {
            let memory = memory.parse().unwrap();
            for (cpus, expected) in [(18, on_large), (1, on_small)] {
                let found = default_size(host(cpus, 64 << 10), Some(memory));
                assert_eq!((found.0, found.1.get()), (memory, expected));
            }
        }
    }

    #[test]
    fn only_what_nobody_has_set_changes() {
        let fitted = |content: &str| {
            let mut config = Config::default();
            config.apply(Layer::parse(content).unwrap(), &Source::File("/a".into()));
            config.fit_to(host(18, 64 << 10));
            let shown = config.show();
            let lines: Vec<_> = shown.lines().take(2).map(ToOwned::to_owned).collect();
            lines.join("\n")
        };
        assert_eq!(
            fitted(""),
            "memory = \"4G\"  # default\ncpus = 8  # default"
        );
        assert_eq!(
            fitted("memory = \"6G\""),
            "memory = \"6G\"  # /a\ncpus = 12  # default for this memory"
        );
        assert_eq!(
            fitted("cpus = 17"),
            "memory = \"4G\"  # default\ncpus = 17  # /a"
        );
        assert_eq!(
            fitted("memory = \"1G\"\ncpus = 9"),
            "memory = \"1G\"  # /a\ncpus = 9  # /a"
        );
    }
}
