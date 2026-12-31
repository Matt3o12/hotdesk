//! The extensions for something that not every computer can give a VM: `[kvm]` lets programs in the VM run VMs of their own,
//! and `[rosetta]` programs for `x86_64`, translated by Apple's Rosetta.

use anyhow::{Context, Result};
use hotdesk_rules::Rule;

/// How the VM recognises the share with Rosetta.
pub const ROSETTA_TAG: &str = "rosetta";

pub const KVM: Extension = Extension {
    name: "KVM",
    section: "kvm",
    script: |require| format!("{}enable_kvm {require}\n", include_str!("enable-kvm.sh")),
};

pub const ROSETTA: Extension = Extension {
    name: "Rosetta",
    section: "rosetta",
    script: |require| {
        let script = include_str!("enable-rosetta.sh");
        format!("{script}enable_rosetta {require} {ROSETTA_TAG}\n")
    },
};

#[derive(Debug)]
pub struct Extension {
    name: &'static str,
    /// In the configuration
    section: &'static str,
    /// What the VM runs at its start, given whether the session depends on it
    script: fn(bool) -> String,
}

/// What a session gets. Nothing if the extension is off.
#[derive(Debug, Default)]
pub struct Provided {
    /// The platform has to do its part.
    pub is_available: bool,
    pub rules: Vec<Rule>,
    /// Why the VM does not have it, although the user wants it.
    pub warning: Option<String>,
}

impl Extension {
    /// `check` fails with the reason if the platform cannot do it. It is only used if the extension is on.
    ///
    /// Fails for the same reason if the user requires it.
    pub fn provide(
        &self,
        enable: bool,
        require: bool,
        check: impl FnOnce() -> Result<()>,
    ) -> Result<Provided> {
        let Self {
            name,
            section,
            script,
        } = self;
        if !enable {
            return Ok(Provided::default());
        }
        match check() {
            Ok(()) => Ok(Provided {
                is_available: true,
                rules: vec![Rule::Script(script(require))],
                warning: None,
            }),
            Err(error) if require => Err(error).context(format!(
                "{name} is not available. To start without it, set 'require = false' in the section [{section}]"
            )),
            Err(error) => Ok(Provided {
                warning: Some(format!("the VM has no {name}: {error:#}")),
                ..Provided::default()
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::bail;

    #[test]
    fn nothing_happens_if_it_is_off() {
        let kvm = KVM.provide(false, true, || panic!("this takes time"));
        let kvm = kvm.unwrap();
        assert!(!kvm.is_available && kvm.rules.is_empty() && kvm.warning.is_none());
    }

    #[test]
    fn it_can_be_required() {
        for (extension, call) in [
            (KVM, "\nenable_kvm true\n"),
            (ROSETTA, "\nenable_rosetta true rosetta\n"),
        ] {
            let available = extension.provide(true, true, || Ok(())).unwrap();
            assert!(available.is_available && available.warning.is_none());
            let [Rule::Script(script)] = &available.rules[..] else {
                panic!("{:?}", available.rules);
            };
            assert!(script.ends_with(call), "{script}");
        }

        let error = KVM.provide(true, true, || bail!("too old")).unwrap_err();
        assert_eq!(
            format!("{error:#}"),
            "KVM is not available. To start without it, set 'require = false' in the section [kvm]: too old"
        );
        let without = ROSETTA.provide(true, false, || bail!("only for Macs"));
        let without = without.unwrap();
        assert!(!without.is_available && without.rules.is_empty());
        assert_eq!(
            without.warning.unwrap(),
            "the VM has no Rosetta: only for Macs"
        );
    }
}
