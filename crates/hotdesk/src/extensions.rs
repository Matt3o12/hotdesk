//! Combines what the extensions need that are on.

use anyhow::Result;
use hotdesk_config::Config;
use hotdesk_notice::notice;
use hotdesk_rules::Rule;
use hotdesk_vm::Backend;

pub struct Extensions {
    /// The platform has to let the VM run others.
    pub nested: bool,
    /// The platform has to share its translator with this tag.
    pub translator: Option<&'static str>,
    pub rules: Vec<Rule>,
}

/// Fails if this computer cannot do something that the user requires, and mentions what is missing otherwise.
pub fn extensions(config: &Config, backend: &impl Backend) -> Result<Extensions> {
    let settings = &config.kvm;
    let kvm = hotdesk_kvm::kvm(settings.enable.value, settings.require.value, || {
        backend.check_nesting()
    })?;
    let settings = &config.rosetta;
    let rosetta = hotdesk_rosetta::rosetta(settings.enable.value, settings.require.value, || {
        backend.check_translator()
    })?;
    let docker = hotdesk_docker::rules(config.docker.enable.value);
    for warning in [kvm.warning, rosetta.warning].into_iter().flatten() {
        notice(warning);
    }
    Ok(Extensions {
        nested: kvm.nested,
        translator: rosetta.translator,
        rules: [kvm.rules, rosetta.rules, docker].concat(),
    })
}
