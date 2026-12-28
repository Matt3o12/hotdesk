//! The extensions for toolchains, such as `[cargo]`: caches that fit most projects.
//!
//! They install nothing, because the toolchain comes from the project's dev shell.

use anyhow::{Result, ensure};
use hotdesk_config::{Cache, Cargo, Config, Key, Kind, Setting, Source, Switch};

const CARGO_TARGET: &str = "cargo-target";

/// Adds the caches of all toolchains that are on. Has to come after all other sources, because every entry of the
/// user with the same name wins, also one that is switched off.
///
/// Fails if a setting of a toolchain has no effect because of that.
pub fn add_caches(config: &mut Config) -> Result<()> {
    if config.cargo.enable.value {
        let caches = cargo(&config.cargo);
        add(config, "cargo", caches);
        check_cargo(config)?;
    }
    Ok(())
}

fn add<const N: usize>(config: &mut Config, extension: &'static str, caches: [(&str, Cache); N]) {
    for (name, cache) in caches {
        // An entry that says the same changes nothing. `hotdesk config` prints one.
        let same = Switch(Some(Cache {
            is_copied: false,
            ..cache.clone()
        }));
        let entry = config.caches.0.entry(name.to_owned());
        let setting = entry.or_insert_with(|| Setting {
            value: same.clone(),
            source: Source::Extension(extension),
        });
        if setting.value == same {
            setting.value = Switch(Some(cache));
        }
    }
}

fn cache(path: &str, key: Key) -> Cache {
    Cache {
        path: path.to_owned(),
        kind: Kind::Copy,
        key,
        is_copied: false,
    }
}

/// Only what Cargo can download or build again. Its login and settings are next to these folders.
fn cargo(settings: &Cargo) -> [(&'static str, Cache); 3] {
    let target = Cache {
        is_copied: settings.copy_target.value,
        // Worktrees with different code would replace each other's builds.
        ..cache(&settings.target.value, Key::Worktree)
    };
    [
        ("cargo-registry", cache("~/.cargo/registry", Key::Repo)),
        ("cargo-git", cache("~/.cargo/git", Key::Repo)),
        (CARGO_TARGET, target),
    ]
}

/// Only about settings in the same place as the entry. A project can replace the cache, whatever the global file says.
/// Without the cache, nobody expects an effect.
fn check_cargo(config: &Config) -> Result<()> {
    let Some(Setting {
        value: Switch(Some(cache)),
        source,
    }) = config.caches.0.get(CARGO_TARGET)
    else {
        return Ok(());
    };
    let Cargo {
        target,
        copy_target,
        ..
    } = &config.cargo;
    let has_target = cache.path == target.value;
    let has_copy = cache.is_copied || !copy_target.value;
    for (name, origin, has_effect) in [
        ("target", &target.source, has_target),
        ("copy-target", &copy_target.source, has_copy),
    ] {
        ensure!(
            has_effect || origin != source,
            "'{name}' under [cargo] has no effect, because '{CARGO_TARGET}' under [caches] replaces this cache. Remove \
             one of the two in {source}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hotdesk_config::Layer;

    /// The settings after these files, from general to specific.
    fn config(files: &[&str]) -> Result<Config> {
        let mut config = Config::default();
        for (number, content) in files.iter().enumerate() {
            let source = Source::File(number.to_string().into());
            config.apply(Layer::parse(content).unwrap(), &source);
        }
        add_caches(&mut config)?;
        Ok(config)
    }

    /// The active caches: name, path, key and source.
    fn caches(files: &[&str]) -> Vec<[String; 4]> {
        let config = config(files).unwrap();
        let caches = config.caches.active();
        let caches = caches.map(|(name, cache, source)| {
            let Cache { path, key, .. } = cache;
            [name, path, &key.to_string(), &source.to_string()].map(str::to_owned)
        });
        caches.collect()
    }

    const ENABLE: &str = "[cargo]\nenable = true\n";
    const EXTENSION: &str = "the extension [cargo]";
    const REGISTRY: [&str; 4] = ["cargo-registry", "~/.cargo/registry", ":repo", EXTENSION];
    const GIT: [&str; 4] = ["cargo-git", "~/.cargo/git", ":repo", EXTENSION];
    const TARGET: [&str; 4] = ["cargo-target", "target", ":worktree", EXTENSION];

    #[test]
    fn cargo_has_three_caches_if_it_is_on() {
        assert_eq!(caches(&[ENABLE]), [GIT, REGISTRY, TARGET]);
        assert_eq!(caches(&[]), [[""; 4]; 0]);
        let off = "[cargo]\nenable = false";
        assert_eq!(caches(&[ENABLE, off]), [[""; 4]; 0]);
    }

    #[test]
    fn every_entry_of_the_user_wins() {
        let own = "[caches]\ncargo-target = \"backend/target\"\ncargo-git = false";
        // Nothing is left of the default, also not its key.
        let target = |source| ["cargo-target", "backend/target", ":repo", source];
        assert_eq!(caches(&[ENABLE, own]), [REGISTRY, target("1")]);
        // Also if a more specific file switches the extension on
        assert_eq!(caches(&[own, ENABLE]), [REGISTRY, target("0")]);
    }

    #[test]
    fn the_target_folder_of_cargo_can_be_elsewhere() {
        let elsewhere = "[cargo]\ntarget = \"backend/target\"";
        let target = ["cargo-target", "backend/target", ":worktree", EXTENSION];
        assert_eq!(caches(&[elsewhere, ENABLE]), [GIT, REGISTRY, target]);

        let own = "[caches]\ncargo-target = \"other\"";
        let both = format!("{elsewhere}\n{own}");
        let error = config(&[ENABLE, &both]).unwrap_err().to_string();
        assert!(error.contains("'target' under [cargo]"), "{error}");
        assert!(error.ends_with("in 1"), "{error}");
        // Without the extension, nothing has an effect.
        config(&[&both]).unwrap();
        // The project decides.
        let replaced = ["cargo-target", "other", ":repo", "2"];
        assert_eq!(caches(&[ENABLE, elsewhere, own]), [GIT, REGISTRY, replaced]);
        let off = "[caches]\ncargo-target = false";
        assert_eq!(caches(&[ENABLE, elsewhere, off]), [GIT, REGISTRY]);
        assert_eq!(
            caches(&[ENABLE, &format!("{elsewhere}\n{off}")]),
            [GIT, REGISTRY]
        );
    }

    #[test]
    fn only_the_target_folder_can_be_copied() {
        let copy = "[cargo]\ncopy-target = true";
        let copied = |files: &[&str]| {
            let config = config(files).unwrap();
            let caches = config.caches.active();
            let copied = caches.filter(|(_, cache, _)| cache.is_copied);
            copied.map(|(name, ..)| name.to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(copied(&[ENABLE]), [""; 0]);
        assert_eq!(copied(&[ENABLE, copy]), ["cargo-target"]);
        let same = "[caches]\ncargo-target = { path = \"target\", key = \":worktree\" }";
        assert_eq!(copied(&[ENABLE, copy, same]), ["cargo-target"]);
        let own = "[caches]\ncargo-target = \"target\"";
        let error = config(&[ENABLE, &format!("{copy}\n{own}")]).unwrap_err();
        let error = error.to_string();
        assert!(error.contains("'copy-target' under [cargo]"), "{error}");
        let off = "[caches]\ncargo-target = false";
        for files in [[ENABLE, copy, own], [ENABLE, copy, off]] {
            assert_eq!(copied(&files), [""; 0]);
        }
        assert_eq!(copied(&[ENABLE, &format!("{copy}\n{off}")]), [""; 0]);
    }

    #[test]
    fn what_is_shown_can_be_used_as_a_file() {
        let first = config(&[ENABLE, "[cargo]\ntarget = \"a\"\ncopy-target = true"]).unwrap();
        let second = config(&[&first.show()]).unwrap();
        let caches = |config: &Config| {
            let caches = config.caches.active();
            let caches = caches.map(|(name, cache, _)| (name.to_owned(), cache.clone()));
            caches.collect::<Vec<_>>()
        };
        assert_eq!(caches(&second), caches(&first));
    }
}
