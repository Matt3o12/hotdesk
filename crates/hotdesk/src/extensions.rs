//! Combines what the extensions need that are on, and what the VM needs for pasting and the editor.

use std::{env, path::PathBuf};

use anyhow::Result;
use hotdesk_config::Config;
use hotdesk_notice::notice;
use hotdesk_rules::Rule;
use hotdesk_vm::Backend;

use crate::editor;

/// Agents get the images from this program.
const WITHOUT_PASTING: &str = "rm -f /usr/local/bin/wl-paste\n";

pub struct Extensions {
    /// The platform has to let the VM run others.
    pub nested: bool,
    /// The platform has to share its translator with this tag.
    pub translator: Option<&'static str>,
    pub rules: Vec<Rule>,
}

/// What Nix needs. `builds` is the folder with what sessions have built, which only they get.
pub fn nix(config: &Config, builds: Option<PathBuf>) -> Vec<Rule> {
    let caches = config.nix.caches.active();
    let caches = caches.map(|(_, cache, _)| hotdesk_nix::Cache {
        url: &cache.url,
        public_keys: &cache.public_keys,
    });
    hotdesk_nix::rules(caches, builds)
}

/// What the VM gets for everything that does not depend on this computer. `builds` is the folder with what Nix has built, if
/// it can be used.
pub fn rules(config: &Config, builds: Option<PathBuf>) -> Vec<Rule> {
    let docker = hotdesk_docker::rules(config.docker.enable.value);
    let paste = (!config.paste.enable.value).then(|| Rule::Script(WITHOUT_PASTING.to_owned()));
    let editor = editor::rules(config, |name| env::var_os(name));
    [
        docker,
        nix(config, builds),
        paste.into_iter().collect(),
        editor,
    ]
    .concat()
}

/// Fails if this computer cannot do something that the user requires, and mentions what is missing otherwise.
/// `builds` is that of [`rules`].
pub fn extensions(
    config: &Config,
    backend: &impl Backend,
    builds: Option<PathBuf>,
) -> Result<Extensions> {
    let settings = &config.kvm;
    let kvm = hotdesk_kvm::kvm(settings.enable.value, settings.require.value, || {
        backend.check_nesting()
    })?;
    let settings = &config.rosetta;
    let rosetta = hotdesk_rosetta::rosetta(settings.enable.value, settings.require.value, || {
        backend.check_translator()
    })?;
    for warning in [kvm.warning, rosetta.warning].into_iter().flatten() {
        notice(warning);
    }
    Ok(Extensions {
        nested: kvm.nested,
        translator: rosetta.translator,
        rules: [kvm.rules, rosetta.rules, rules(config, builds)].concat(),
    })
}
