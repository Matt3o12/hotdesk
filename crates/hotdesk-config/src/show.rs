//! Prints settings in the same form as in a file, each with its source.
//!
//! The text can come from anywhere, so nothing in it may control the terminal or look like another line.

use std::fmt::{Display, Write};

use hotdesk_notice::{is_visible, printable};

use crate::{
    BinaryCache, Cache, Cargo, Config, Editor, Entries, File, Kind, Mount, Paste, Port, Setting,
    Source, Switch, Variable,
};

impl Config {
    /// Can be used as a file again. Contains no secrets, only where they are.
    pub fn show(&self) -> String {
        let mut text = String::new();
        let line = |text: &mut String, name: &str, value: &str, source: &Source| {
            let source = printable(&source.to_string());
            let _ = writeln!(text, "{name} = {value}  # {source}");
        };
        let Self {
            memory,
            cpus,
            dev_shell,
            dev_shell_refresh,
            mounts,
            files,
            env,
            caches,
            ports,
            git,
            kvm,
            rosetta,
            docker,
            cargo,
            nix,
            paste,
            editor,
            dialogs,
        } = self;
        line(
            &mut text,
            "memory",
            &quote(&memory.value.to_string()),
            &memory.source,
        );
        line(&mut text, "cpus", &cpus.value.to_string(), &cpus.source);
        match &dev_shell.value {
            Some(name) => line(&mut text, "dev-shell", &quote(name), &dev_shell.source),
            None => text.push_str("# dev-shell: that of the project, if it has one\n"),
        }
        line(
            &mut text,
            "dev-shell-refresh",
            &quote(&dev_shell_refresh.value.to_string()),
            &dev_shell_refresh.source,
        );
        section(&mut text, "mounts", mounts, |Mount { path, read_only }| {
            let path = quote(&path.display().to_string());
            format!("{{ path = {path}, read-only = {read_only} }}")
        });
        section(&mut text, "files", files, |File { source, target }| {
            let source = quote(&source.display().to_string());
            match target {
                Some(target) => format!("{{ source = {source}, target = {} }}", quote(target)),
                None => source,
            }
        });
        section(&mut text, "env", env, |variable| match variable {
            Variable::Value(value) => quote(value),
            Variable::File(path) => format!("{{ file = {} }}", quote(&path.display().to_string())),
            Variable::Forward => "{ forward = true }".to_owned(),
        });
        section(&mut text, "caches", caches, |cache| {
            // The extension that copies it says so in its section.
            let Cache {
                path,
                kind,
                key,
                is_copied: _,
            } = cache;
            let Kind::Copy = kind;
            let (path, key) = (quote(path), quote(&key.to_string()));
            format!("{{ path = {path}, type = \"copy\", key = {key} }}")
        });
        section(&mut text, "ports", ports, |Port { port }| port.to_string());
        section(&mut text, "nix.caches", &nix.caches, |cache| {
            let BinaryCache { url, public_keys } = cache;
            let keys: Vec<_> = public_keys.iter().map(|key| quote(key)).collect();
            let (url, keys) = (quote(url), keys.join(", "));
            format!("{{ url = {url}, public-keys = [{keys}] }}")
        });
        for (section, settings) in [
            (
                "git",
                &[
                    ("copy-ignore", &git.copy_ignore),
                    ("other-worktrees", &git.other_worktrees),
                ][..],
            ),
            ("kvm", &[("enable", &kvm.enable), ("require", &kvm.require)]),
            (
                "rosetta",
                &[("enable", &rosetta.enable), ("require", &rosetta.require)],
            ),
            ("docker", &[("enable", &docker.enable)]),
        ] {
            self::settings(&mut text, section, settings);
        }
        show_cargo(&mut text, cargo);
        show_paste(&mut text, paste);
        show_editor(&mut text, editor);
        settings(&mut text, "dialogs", &[("delay", &dialogs.delay)]);
        text
    }
}

fn show_paste(text: &mut String, paste: &Paste) {
    let folders = paste.allow.value.iter();
    let folders: Vec<_> = folders
        .map(|folder| quote(&folder.display().to_string()))
        .collect();
    let allow = Setting {
        value: format!("[{}]", folders.join(", ")),
        source: paste.allow.source.clone(),
    };
    let enable = Setting {
        value: paste.enable.value.to_string(),
        source: paste.enable.source.clone(),
    };
    let all = [("enable", &enable), ("allow", &allow)];
    settings(text, "paste", &all);
}

fn show_editor(text: &mut String, editor: &Editor) {
    let Editor {
        enable,
        command,
        replace,
    } = editor;
    let names: Vec<_> = replace.value.iter().map(|name| quote(name)).collect();
    let replace = Setting {
        value: format!("[{}]", names.join(", ")),
        source: replace.source.clone(),
    };
    let enable = Setting {
        value: enable.value.to_string(),
        source: enable.source.clone(),
    };
    let all = [("enable", &enable), ("replace", &replace)];
    settings(text, "editor", &all);
    match &command.value {
        Some(value) => {
            let source = printable(&command.source.to_string());
            let _ = writeln!(text, "command = {}  # {source}", quote(value));
        }
        None => text.push_str("# command: VISUAL or EDITOR of the host, if it has one\n"),
    }
}

fn show_cargo(text: &mut String, cargo: &Cargo) {
    let Cargo {
        enable,
        target,
        copy_target,
    } = cargo;
    let target = Setting {
        value: quote(&target.value),
        source: target.source.clone(),
    };
    let [enable, copy_target] = [enable, copy_target].map(|setting| Setting {
        value: setting.value.to_string(),
        source: setting.source.clone(),
    });
    let all = [
        ("enable", &enable),
        ("target", &target),
        ("copy-target", &copy_target),
    ];
    settings(text, "cargo", &all);
}

fn settings<T: Display>(text: &mut String, section: &str, settings: &[(&str, &Setting<T>)]) {
    let _ = writeln!(text, "\n[{section}]");
    for (name, setting) in settings {
        let source = printable(&setting.source.to_string());
        let _ = writeln!(text, "{name} = {}  # {source}", setting.value);
    }
}

fn section<T>(text: &mut String, name: &str, entries: &Entries<T>, show: impl Fn(&T) -> String) {
    if entries.0.is_empty() {
        return;
    }
    let _ = writeln!(text, "\n[{name}]");
    for (name, setting) in &entries.0 {
        let value = match &setting.value {
            Switch(Some(value)) => show(value),
            Switch(None) => "false".to_owned(),
        };
        let source = printable(&setting.source.to_string());
        let _ = writeln!(text, "{} = {value}  # {source}", key(name));
    }
}

/// The name of a setting or an entry, in quotes if it needs them
pub fn key(name: &str) -> String {
    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if !name.is_empty() && name.chars().all(is_plain) {
        name.to_owned()
    } else {
        quote(name)
    }
}

/// A string for TOML, on one line
pub fn quote(text: &str) -> String {
    let mut quoted = String::from('"');
    for c in text.chars() {
        match c {
            '"' | '\\' => quoted.extend(['\\', c]),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            c if is_visible(c) => quoted.push(c),
            c => {
                let _ = write!(quoted, "\\U{:08X}", u32::from(c));
            }
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Layer;

    const CONTENT: &str = r#"
        memory = "1536M"
        dev-shell = "~/shells#ci"
        dev-shell-refresh = "manual"
        [mounts]
        notes = "/notes"
        "with space" = false
        [files]
        a = "/a"
        b = { source = "/b", target = "~/.b" }
        [env]
        "RUST_*" = { forward = true }
        FIXED = "quote \" and \\"
        TOKEN = { file = "/token" }
        [caches]
        build = "target"
        shared = { path = "~/.a", key = "work" }
        [ports]
        web = 3000
        own = { port = 4000 }
        db = false
        [nix.caches]
        off = false
        [nix.caches.work]
        url = "https://cache.example.org/main"
        public-keys = ["main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="]
        [git]
        copy-ignore = false
        [kvm]
        enable = true
        [docker]
        enable = true
        [cargo]
        enable = true
        target = "backend/target"
        copy-target = true
        [paste]
        enable = false
        allow = ["/a \"b\"", "/c"]
        [editor]
        enable = false
        command = "code --wait \"a b\""
        replace = ["vim", "nvim"]
        [dialogs]
        delay = 1.5
    "#;

    fn config(content: &str, file: &str) -> Config {
        let mut config = Config::default();
        config.apply(Layer::parse(content).unwrap(), &Source::File(file.into()));
        config
    }

    #[test]
    fn every_setting_has_a_source() {
        let mut config = config(CONTENT, "/x.toml");
        config.cpus.value = 3.try_into().unwrap();
        assert_eq!(
            config.show(),
            r#"memory = "1536M"  # /x.toml
cpus = 3  # default
dev-shell = "~/shells#ci"  # /x.toml
dev-shell-refresh = "manual"  # /x.toml

[mounts]
notes = { path = "/notes", read-only = false }  # /x.toml
"with space" = false  # /x.toml

[files]
a = "/a"  # /x.toml
b = { source = "/b", target = "~/.b" }  # /x.toml

[env]
FIXED = "quote \" and \\"  # /x.toml
"RUST_*" = { forward = true }  # /x.toml
TOKEN = { file = "/token" }  # /x.toml

[caches]
build = { path = "target", type = "copy", key = ":repo" }  # /x.toml
shared = { path = "~/.a", type = "copy", key = "work" }  # /x.toml

[ports]
db = false  # /x.toml
own = 4000  # /x.toml
web = 3000  # /x.toml

[nix.caches]
off = false  # /x.toml
work = { url = "https://cache.example.org/main", public-keys = ["main:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="] }  # /x.toml

[git]
copy-ignore = false  # /x.toml
other-worktrees = true  # default

[kvm]
enable = true  # /x.toml
require = true  # default

[rosetta]
enable = false  # default
require = true  # default

[docker]
enable = true  # /x.toml

[cargo]
enable = true  # /x.toml
target = "backend/target"  # /x.toml
copy-target = true  # /x.toml

[paste]
enable = false  # /x.toml
allow = ["/a \"b\"", "/c"]  # /x.toml

[editor]
enable = false  # /x.toml
replace = ["vim", "nvim"]  # /x.toml
command = "code --wait \"a b\""  # /x.toml

[dialogs]
delay = 1.5  # /x.toml
"#
        );
    }

    #[test]
    fn the_result_means_the_same_as_the_files() {
        let strange = "[env]\nA = \"\\u001b]0;x\\u0007\\n# B\\u202e \\u00e9\\t\"\n\
                       [mounts]\n\"a\\nb = 1\" = \"/\\u0000\\u009b\"";
        assert!(
            Layer::parse(strange).is_err(),
            "a zero is no part of a path"
        );
        for content in [CONTENT, &strange.replace("\\u0000", ""), ""] {
            let first = config(content, "/x\n\x1b.toml");
            let shown = first.show();
            assert!(
                shown.chars().all(|c| c == '\n' || is_visible(c)),
                "{shown:?}"
            );
            let second = config(&shown, "/x\n\x1b.toml");
            assert_eq!(second.mounts, first.mounts);
            assert_eq!(second.files, first.files);
            assert_eq!(second.env, first.env);
            assert_eq!(second.caches, first.caches);
            assert_eq!(second.ports, first.ports);
            assert_eq!(second.nix, first.nix);
            assert_eq!(second.paste.enable.value, first.paste.enable.value);
            assert_eq!(second.paste.allow.value, first.paste.allow.value);
            assert_eq!(second.editor.enable.value, first.editor.enable.value);
            assert_eq!(second.editor.command.value, first.editor.command.value);
            assert_eq!(second.editor.replace.value, first.editor.replace.value);
            assert_eq!(second.dialogs.delay.value, first.dialogs.delay.value);
            assert_eq!(second.show().lines().count(), shown.lines().count());
        }
    }
}
