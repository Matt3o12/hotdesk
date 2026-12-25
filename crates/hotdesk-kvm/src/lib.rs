//! The extension `[kvm]`: programs in the VM can run VMs of their own.

use anyhow::{Context, Result};
use hotdesk_rules::Rule;

const ENABLE: &str = include_str!("enable-kvm.sh");

/// What a session needs for it. Nothing if it is off.
#[derive(Debug, Default)]
pub struct Kvm {
    /// The platform has to let the VM run others.
    pub nested: bool,
    pub rules: Vec<Rule>,
    /// Why the VM has no KVM, although the user wants it.
    pub warning: Option<String>,
}

/// `check` fails with the reason if the platform cannot do it. It is only used if the extension is on.
///
/// Fails for the same reason if the user requires it.
pub fn kvm(enable: bool, require: bool, check: impl FnOnce() -> Result<()>) -> Result<Kvm> {
    if !enable {
        return Ok(Kvm::default());
    }
    match check() {
        Ok(()) => Ok(Kvm {
            nested: true,
            rules: vec![Rule::Script(format!("{ENABLE}enable_kvm {require}\n"))],
            warning: None,
        }),
        Err(error) if require => Err(error).context(
            "KVM is not available. To start without it, set 'require = false' in the section [kvm]",
        ),
        Err(error) => Ok(Kvm {
            warning: Some(format!("the VM has no KVM: {error:#}")),
            ..Kvm::default()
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
    fn a_kernel_without_kvm_is_mentioned() {
        // Macs have no /dev/kvm either.
        for (required, status) in [(true, 1), (false, 0)] {
            let script = format!("set -eu\n{ENABLE}enable_kvm {required}\n");
            let output = Command::new("sh").arg("-c").arg(script).output().unwrap();
            assert_eq!(output.status.code(), Some(status));
            assert!(output.stderr.starts_with(b"the VM has no KVM"));
        }
    }

    #[test]
    fn nothing_happens_if_it_is_off() {
        let kvm = kvm(false, true, || panic!("this takes time")).unwrap();
        assert!(!kvm.nested && kvm.rules.is_empty() && kvm.warning.is_none());
    }

    #[test]
    fn it_can_be_required() {
        let available = kvm(true, true, || Ok(())).unwrap();
        assert!(available.nested && available.warning.is_none());
        assert_eq!(available.rules.len(), 1);

        let error = kvm(true, true, || bail!("too old")).unwrap_err();
        let error = format!("{error:#}");
        assert!(error.contains("require = false"), "{error}");
        assert!(error.ends_with("too old"), "{error}");

        let without = kvm(true, false, || bail!("too old")).unwrap();
        assert!(!without.nested && without.rules.is_empty());
        assert_eq!(without.warning.unwrap(), "the VM has no KVM: too old");
    }
}
