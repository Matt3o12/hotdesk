//! Whether the VMs of this computer give memory back while they run.

use anyhow::{Result, anyhow};
use hotdesk_config::{ReturnMemory, Setting};
use hotdesk_vm::{Backend, Returning};

/// Fails if the user wants it, and this platform cannot do it.
pub fn is_on(wanted: &Setting<ReturnMemory>, backend: &dyn Backend) -> Result<bool> {
    match wanted.value {
        ReturnMemory::Never => Ok(false),
        ReturnMemory::Auto => Ok(matches!(backend.returning(), Ok(Returning::Cheap))),
        ReturnMemory::Always => backend.returning().map(|_| true).map_err(|error| {
            anyhow!(
                "return-memory = true in {} is not possible: {error:#}. With \"auto\", they only do it on computers where \
                 that works well",
                wanted.source
            )
        }),
    }
}

/// What `hotdesk doctor` says about it, and whether memory is returned. Nothing if this platform cannot do it, which
/// nobody can change.
pub fn describe(wanted: ReturnMemory, backend: &dyn Backend) -> Option<(bool, String)> {
    let returning = backend.returning().ok()?;
    Some(match (wanted, returning) {
        (ReturnMemory::Never, _) => (
            false,
            "VMs keep the memory that they have used until they end, because return-memory is off"
                .to_owned(),
        ),
        (ReturnMemory::Auto, Returning::Slow(reason)) => (
            false,
            format!("VMs keep the memory that they have used until they end, because {reason}"),
        ),
        (ReturnMemory::Auto | ReturnMemory::Always, Returning::Cheap) => {
            (true, "VMs return what they no longer need".to_owned())
        }
        (ReturnMemory::Always, Returning::Slow(reason)) => (
            true,
            format!(
                "VMs return what they no longer need. That makes them slower, because {reason}"
            ),
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context;
    use hotdesk_config::Source;
    use hotdesk_vm::{Launch, Machine};

    /// A platform for which this costs nothing, costs something, or is not possible
    struct Platform(Option<bool>);

    impl Backend for Platform {
        fn command(&self, _: &Machine) -> Result<Launch> {
            unreachable!()
        }

        fn check(&self) -> Result<()> {
            Ok(())
        }

        fn check_resources(&self, _: u32, _: u64) -> Result<()> {
            Ok(())
        }

        fn check_nesting(&self) -> Result<()> {
            Ok(())
        }

        fn check_translator(&self) -> Result<()> {
            Ok(())
        }

        fn returning(&self) -> Result<Returning> {
            let is_cheap = self.0.context("not here")?;
            Ok(if is_cheap {
                Returning::Cheap
            } else {
                Returning::Slow("of a setting".to_owned())
            })
        }
    }

    #[test]
    fn it_follows_from_the_setting_and_the_computer() {
        use ReturnMemory::{Always, Auto, Never};
        for (wanted, platform, expected) in [
            (Auto, Some(true), Some(true)),
            (Auto, Some(false), Some(false)),
            (Auto, None, Some(false)),
            (Always, Some(true), Some(true)),
            (Always, Some(false), Some(true)),
            (Always, None, None),
            (Never, Some(true), Some(false)),
            (Never, None, Some(false)),
        ] {
            let setting = Setting {
                value: wanted,
                source: Source::File("/config.toml".into()),
            };
            let found = is_on(&setting, &Platform(platform));
            if let Err(error) = &found {
                let error = format!("{error:#}");
                assert!(
                    error.contains("/config.toml is not possible: not here."),
                    "{error}"
                );
            }
            assert_eq!(found.ok(), expected, "{wanted} {platform:?}");
            // What the user reads is the same.
            let described = describe(wanted, &Platform(platform));
            if let Some((is_on, text)) = &described {
                assert_eq!(Some(*is_on), expected, "{wanted} {platform:?}");
                let names_reason = text.contains("of a setting");
                assert_eq!(names_reason, platform == Some(false) && wanted != Never);
            }
            assert_eq!(described.is_some(), platform.is_some());
        }
    }
}
