//! Prints settings in the same form as in a file, each with its source.
//!
//! The text can come from anywhere, so nothing in it may control the terminal or look like another line.

use std::fmt::{Display, Write};

use hotdesk_notice::{is_visible, printable};

use crate::{
    BinaryCache, Cache, Cargo, Config, Dialogs, Docker, Editor, Entries, File, Git, Kind, Kvm,
    Mount, Nix, Paste, Port, Rosetta, Setting, Source, Variable,
};

impl Config {
    /// Can be used as a file again. Contains no secrets, only where they are.
    pub fn show(&self) -> String {
        // Nothing stands for "the others", so the compiler finds a new setting that is missing here.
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
        let mut shown = Shown::default();
        shown.setting("memory", memory, quoted);
        shown.setting("cpus", cpus, plain);
        let missing = "that of the project, if it has one";
        shown.optional("dev-shell", dev_shell.as_ref(), missing);
        shown.setting("dev-shell-refresh", dev_shell_refresh, quoted);
        shown.entries("mounts", mounts, mount);
        shown.entries("files", files, file);
        shown.entries("env", env, variable);
        shown.entries("caches", caches, cache);
        shown.entries("ports", ports, |Port { port }| port.to_string());
        let Nix { caches } = nix;
        shown.entries("nix.caches", caches, binary_cache);
        let Git {
            copy_ignore,
            other_worktrees,
        } = git;
        shown.section("git");
        shown.setting("copy-ignore", copy_ignore, plain);
        shown.setting("other-worktrees", other_worktrees, plain);
        let Kvm { enable, require } = kvm;
        shown.section("kvm");
        shown.setting("enable", enable, plain);
        shown.setting("require", require, plain);
        let Rosetta { enable, require } = rosetta;
        shown.section("rosetta");
        shown.setting("enable", enable, plain);
        shown.setting("require", require, plain);
        let Docker { enable } = docker;
        shown.section("docker");
        shown.setting("enable", enable, plain);
        let Cargo {
            enable,
            target,
            copy_target,
        } = cargo;
        shown.section("cargo");
        shown.setting("enable", enable, plain);
        shown.setting("target", target, quoted);
        shown.setting("copy-target", copy_target, plain);
        let Paste { enable, allow } = paste;
        shown.section("paste");
        shown.setting("enable", enable, plain);
        shown.setting("allow", allow, |folders| {
            list(folders.iter().map(|folder| folder.display()))
        });
        let Editor {
            enable,
            command,
            replace,
        } = editor;
        shown.section("editor");
        shown.setting("enable", enable, plain);
        shown.setting("replace", replace, |names| list(names));
        let missing = "VISUAL or EDITOR of the host, if it has one";
        shown.optional("command", command.as_ref(), missing);
        let Dialogs { delay } = dialogs;
        shown.section("dialogs");
        shown.setting("delay", delay, plain);
        shown.0
    }
}

fn mount(Mount { path, read_only }: &Mount) -> String {
    let path = quoted(&path.display());
    format!("{{ path = {path}, read-only = {read_only} }}")
}

fn file(File { source, target }: &File) -> String {
    let source = quoted(&source.display());
    match target {
        Some(target) => format!("{{ source = {source}, target = {} }}", quote(target)),
        None => source,
    }
}

fn variable(variable: &Variable) -> String {
    match variable {
        Variable::Value(value) => quote(value),
        Variable::File(path) => format!("{{ file = {} }}", quoted(&path.display())),
        Variable::Forward => "{ forward = true }".to_owned(),
    }
}

fn cache(cache: &Cache) -> String {
    // The extension that copies it says so in its section.
    let Cache {
        path,
        kind: Kind::Copy,
        key,
        is_copied: _,
    } = cache;
    let (path, key) = (quote(path), quoted(key));
    format!("{{ path = {path}, type = \"copy\", key = {key} }}")
}

fn binary_cache(BinaryCache { url, public_keys }: &BinaryCache) -> String {
    let (url, keys) = (quote(url), list(public_keys));
    format!("{{ url = {url}, public-keys = {keys} }}")
}

/// The lines so far
#[derive(Default)]
struct Shown(String);

impl Shown {
    fn section(&mut self, name: &str) {
        let _ = writeln!(self.0, "\n[{name}]");
    }

    fn setting<T>(&mut self, name: &str, setting: &Setting<T>, show: impl Fn(&T) -> String) {
        self.line(name, &show(&setting.value), &setting.source);
    }

    /// If it is missing, a comment says what counts instead.
    fn optional(&mut self, name: &str, setting: Option<&Setting<impl Display>>, missing: &str) {
        match setting {
            Some(setting) => self.setting(name, setting, quoted),
            None => {
                let _ = writeln!(self.0, "# {name}: {missing}");
            }
        }
    }

    /// A section with entries, if there are any
    fn entries<T>(&mut self, name: &str, entries: &Entries<T>, show: impl Fn(&T) -> String) {
        if entries.0.is_empty() {
            return;
        }
        self.section(name);
        for (name, setting) in &entries.0 {
            let value = setting.value.0.as_ref();
            let value = value.map_or("false".to_owned(), &show);
            self.line(&key(name), &value, &setting.source);
        }
    }

    fn line(&mut self, name: &str, value: &str, source: &Source) {
        let source = printable(&source.to_string());
        let _ = writeln!(self.0, "{name} = {value}  # {source}");
    }
}

fn plain(value: &impl Display) -> String {
    value.to_string()
}

fn quoted(value: &impl Display) -> String {
    quote(&value.to_string())
}

fn list(values: impl IntoIterator<Item: Display>) -> String {
    let values: Vec<_> = values.into_iter().map(|value| quoted(&value)).collect();
    format!("[{}]", values.join(", "))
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
            let command = |config: &Config| config.editor.command.clone().map(|one| one.value);
            assert_eq!(command(&second), command(&first));
            assert_eq!(second.editor.replace.value, first.editor.replace.value);
            assert_eq!(second.dialogs.delay.value, first.dialogs.delay.value);
            assert_eq!(second.show().lines().count(), shown.lines().count());
        }
    }
}
