//! The extension `[rosetta]`: programs for `x86_64` run in the VM, translated by Apple's Rosetta.

use anyhow::{Context, Result};
use hotdesk_rules::Rule;

const ENABLE: &str = include_str!("enable-rosetta.sh");

/// How the VM recognises the share with Rosetta.
const TAG: &str = "rosetta";

/// What a session needs for it. Nothing if it is off.
#[derive(Debug, Default)]
pub struct Rosetta {
    /// The platform has to share its translator with this tag.
    pub translator: Option<&'static str>,
    pub rules: Vec<Rule>,
    /// Why the VM has no Rosetta, although the user wants it.
    pub warning: Option<String>,
}

/// `check` fails with the reason if the platform does not have it. It is only used if the extension is on.
///
/// Fails for the same reason if the user requires it.
pub fn rosetta(enable: bool, require: bool, check: impl FnOnce() -> Result<()>) -> Result<Rosetta> {
    if !enable {
        return Ok(Rosetta::default());
    }
    match check() {
        Ok(()) => Ok(Rosetta {
            translator: Some(TAG),
            rules: vec![Rule::Script(format!(
                "{ENABLE}enable_rosetta {require} {TAG}\n"
            ))],
            warning: None,
        }),
        Err(error) if require => Err(error).context(
            "Rosetta is not available. To start without it, set 'require = false' in the section [rosetta]",
        ),
        Err(error) => Ok(Rosetta {
            warning: Some(format!("the VM has no Rosetta: {error:#}")),
            ..Rosetta::default()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;
    #[cfg(target_os = "macos")]
    use std::process::Command;

    #[test]
    #[cfg(target_os = "macos")]
    fn a_kernel_without_support_is_mentioned() {
        // Macs do not have this folder either.
        for (required, status) in [(true, 1), (false, 0)] {
            let script = format!("set -eu\n{ENABLE}enable_rosetta {required} {TAG}\n");
            let output = Command::new("sh").arg("-c").arg(script).output().unwrap();
            assert_eq!(output.status.code(), Some(status));
            assert!(output.stderr.starts_with(b"the VM has no Rosetta"));
        }
    }

    #[test]
    fn nothing_happens_if_it_is_off() {
        let rosetta = rosetta(false, true, || panic!("this takes time")).unwrap();
        assert!(rosetta.translator.is_none() && rosetta.rules.is_empty());
        assert!(rosetta.warning.is_none());
    }

    #[test]
    fn it_can_be_required() {
        let available = rosetta(true, true, || Ok(())).unwrap();
        assert_eq!(available.translator, Some(TAG));
        assert_eq!(available.rules.len(), 1);
        assert!(available.warning.is_none());

        let error = rosetta(true, true, || bail!("only for Macs")).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("require = false"), "{error}");
        assert!(error.ends_with("only for Macs"), "{error}");

        let without = rosetta(true, false, || bail!("only for Macs")).unwrap();
        assert!(without.translator.is_none() && without.rules.is_empty());
        assert_eq!(
            without.warning.unwrap(),
            "the VM has no Rosetta: only for Macs"
        );
    }
}
