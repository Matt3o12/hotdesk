//! The extension for Nix, which is a part of every VM: it can use more binary caches, and what a session builds is kept
//! for the next one.
//!
//! The image contains the programs for that, see `save-builds` in `nix/vm-image`. They only do something if the settings
//! below name them.

use std::path::PathBuf;

use hotdesk_rules::{Access, File, Finish, Mount, Rule};

/// Stands for what Nix has built, on the host.
pub const NAME: &str = "nix";

/// Everything of Nix in the VM: its store, with the tools of the dev shell, and how programs reach it
pub const FOLDER: &str = "/nix";

/// Nix reads this together with the settings of the image.
const SETTINGS: &str = "/etc/nix/hotdesk.conf";

/// Where the VM finds what earlier sessions have built. The image knows this path as well.
const BUILDS: &str = "/run/hotdesk/nix-builds";

/// Nix asks the cache with the lowest number first. This is the highest one that it accepts.
const LAST: i32 = i32::MAX;

/// A binary cache of the user
#[derive(Debug, Clone, Copy)]
pub struct Cache<'a> {
    pub url: &'a str,
    pub public_keys: &'a [String],
}

/// What a VM needs. `builds` is the folder of the host with what sessions of the project have built. A VM that is not a
/// session must not get it.
pub fn rules<'a>(caches: impl Iterator<Item = Cache<'a>>, builds: Option<PathBuf>) -> Vec<Rule> {
    let mut urls = Vec::new();
    let mut keys = Vec::new();
    for cache in caches {
        urls.push(cache.url.to_owned());
        keys.extend(cache.public_keys.iter().map(String::as_str));
    }
    if urls.is_empty() && builds.is_none() {
        return Vec::new();
    }
    // Otherwise, Nix gives up if a cache does not work or contains something damaged.
    let mut settings = vec!["fallback = true".to_owned()];
    if builds.is_some() {
        // Nobody has signed what is in there, so the caches with signatures come first.
        urls.push(format!("file://{BUILDS}?trusted=true&priority={LAST}"));
        settings.push("post-build-hook = /usr/lib/hotdesk/build-done".to_owned());
    }
    for (name, values) in [
        ("extra-substituters", urls.join(" ")),
        ("extra-trusted-public-keys", keys.join(" ")),
    ] {
        if !values.is_empty() {
            settings.push(format!("{name} = {values}"));
        }
    }
    let mut rules = vec![Rule::File(File::new(SETTINGS, settings.join("\n") + "\n"))];
    if let Some(source) = builds {
        rules.push(Rule::Mount(Mount {
            source,
            target: BUILDS.into(),
            access: Access::Writable,
        }));
        // Other VMs write to the folder at the same time. Without this, they could make root in this one write to
        // something that only it can reach, by putting links there. That includes Nix itself, which writes a file
        // under a name that is easy to guess.
        rules.push(Rule::Script(format!(
            "mount -o remount,bind,nosymfollow {BUILDS}\n"
        )));
        rules.push(Rule::Finish(Finish {
            title: "what Nix has built",
            loss: "Nix has to build again what is not saved yet",
            is_needed: IS_NEEDED,
            script: include_str!("finish-nix.sh"),
        }));
    }
    rules
}

/// Anything new in the store. The settings are from the start of the session.
const IS_NEEDED: &str = "[ /nix/store -nt /etc/nix/hotdesk.conf ]";

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(rules: &[Rule]) -> String {
        match &rules[0] {
            Rule::File(file) => String::from_utf8(file.content.clone()).unwrap(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_caches_of_the_user_are_for_all_vms() {
        let keys = ["a:1".to_owned(), "b:2".to_owned()];
        let caches = [
            Cache {
                url: "https://a",
                public_keys: &keys,
            },
            Cache {
                url: "https://b",
                public_keys: &[],
            },
        ];
        let others = rules(caches.into_iter(), None);
        assert_eq!(others.len(), 1);
        assert_eq!(
            settings(&others),
            "fallback = true\nextra-substituters = https://a https://b\nextra-trusted-public-keys = a:1 b:2\n"
        );
        let session = rules(caches.into_iter(), Some("/builds".into()));
        assert_eq!(session.len(), 4);
        let settings = settings(&session);
        assert!(settings.contains("https://b file:///run/hotdesk/nix-builds?trusted"));
        assert!(settings.contains("post-build-hook"));
    }

    #[test]
    fn a_vm_without_anything_gets_nothing() {
        assert_eq!(rules([].into_iter(), None), []);
    }
}
