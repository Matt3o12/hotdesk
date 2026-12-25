//! Finds out whether a command from the settings works in the VM. Nothing is run for that.

use std::{
    ffi::OsStr,
    fs,
    path::{Path, PathBuf},
};

use crate::{
    Host,
    script::{self, Interpreter},
    store::Copies,
};

/// The shell itself understands these.
const BUILTIN: &[&str] = &[
    ".",
    ":",
    "[",
    "[[",
    "alias",
    "bg",
    "bind",
    "break",
    "builtin",
    "caller",
    "cd",
    "compgen",
    "complete",
    "compopt",
    "continue",
    "declare",
    "dirs",
    "disown",
    "echo",
    "enable",
    "exit",
    "export",
    "false",
    "fc",
    "fg",
    "getopts",
    "hash",
    "help",
    "history",
    "jobs",
    "kill",
    "let",
    "local",
    "logout",
    "mapfile",
    "popd",
    "printf",
    "pushd",
    "pwd",
    "read",
    "readarray",
    "readonly",
    "return",
    "set",
    "shift",
    "shopt",
    "source",
    "suspend",
    "test",
    "times",
    "trap",
    "true",
    "type",
    "typeset",
    "ulimit",
    "umask",
    "unalias",
    "unset",
    "wait",
];

/// With these, it depends on more than the next word what runs.
const KEYWORDS: &[&str] = &[
    "!", "case", "coproc", "eval", "for", "function", "if", "select", "until", "while", "{",
];

/// Programs that start another one, which can be anywhere in their arguments.
const STARTERS: &[&str] = &[
    "ionice", "nice", "parallel", "setsid", "stdbuf", "sudo", "timeout", "xargs",
];

/// These take commands after "-c".
const SHELLS: &[&str] = &["bash", "dash", "sh", "zsh"];

/// The program is the next word.
const PREFIXES: &[&str] = &["/usr/bin/env", "command", "env", "exec", "nohup", "time"];

/// How many scripts can be the interpreter of each other
const MAX_INTERPRETERS: usize = 4;

const PROGRAM_FOLDERS: &[&str] = &["/bin", "/sbin", "/usr/bin", "/usr/local/bin", "/usr/sbin"];

/// Programs in the VM that are found through `PATH`. If there are none, nothing is known about them,
/// and all are expected to exist.
#[derive(Debug)]
pub struct Programs(Vec<PathBuf>);

impl Programs {
    /// From a list with one path per line.
    pub fn new(list: &str) -> Self {
        Self(list.lines().map(PathBuf::from).collect())
    }

    pub fn find(&self, name: &OsStr) -> Option<&Path> {
        self.0
            .iter()
            .find(|path| path.file_name() == Some(name))
            .map(PathBuf::as_path)
    }

    pub fn has(&self, name: &OsStr) -> bool {
        self.0.is_empty() || self.find(name).is_some()
    }

    /// Whether there is a program at this path.
    pub fn contains(&self, path: &Path) -> bool {
        PROGRAM_FOLDERS
            .iter()
            .any(|folder| path.parent() == Some(Path::new(folder)))
            && (self.0.is_empty()
                || self.0.iter().any(|other| {
                    // `/bin` is a link to `/usr/bin`.
                    other == path || other.strip_prefix("/usr").ok() == path.strip_prefix("/").ok()
                }))
    }
}

/// Whether the VM can run something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// As well as on the host
    Works,
    Missing,
    Unknown,
}

impl From<bool> for Check {
    fn from(works: bool) -> Self {
        if works { Self::Works } else { Self::Missing }
    }
}

/// Where the VM finds a file of the host.
enum Place {
    /// At the same path. This is the one without links.
    Visible(PathBuf),
    /// In the store, if it is copied to this path.
    Store(PathBuf),
}

/// A word of a command, as the shell would see it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Word {
    text: String,
    /// The text comes after the home folder, which is another one in the VM.
    in_home: bool,
    /// Has parts that only the shell knows.
    is_unknown: bool,
    /// Something is written to this file, or read from it.
    is_redirected: bool,
}

impl Word {
    /// Contains another command, whose end is not certain.
    fn is_nested(&self) -> bool {
        self.is_unknown && self.text.contains(['(', '`'])
    }
}

/// Whether the VM can run a shell command. Scripts from the Nix store that it needs are copied.
///
/// This only looks at paths, and at programs whose place is easy to recognise. If the first program
/// is missing, so is the command. In all other cases that are not clear, the result is unknown.
pub fn works(command: &str, host: &Host, copies: &mut Copies) -> Check {
    check(&split(command, host), host, copies)
}

/// The same for a program with arguments that starts without a shell.
pub fn works_directly(
    program: &str,
    arguments: &[&str],
    host: &Host,
    copies: &mut Copies,
) -> Check {
    let words: Vec<_> = [program]
        .iter()
        .chain(arguments)
        .map(|text| {
            let text = text
                .replace("${CLAUDE_PROJECT_DIR}", &host.project.to_string_lossy())
                .replace("$CLAUDE_PROJECT_DIR", &host.project.to_string_lossy());
            Word {
                is_unknown: text.contains("${"),
                text,
                ..Word::default()
            }
        })
        .collect();
    check(&[words], host, copies)
}

fn check(commands: &[Vec<Word>], host: &Host, copies: &mut Copies) -> Check {
    let is_assignment = |word: &Word| {
        !word.is_nested()
            && word.text.split_once('=').is_some_and(|(name, _)| {
                !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            })
    };
    let mut result = None;
    let mut is_program = true;
    let mut is_shell = false;
    let mut needed = Vec::new();
    for (position, word) in commands.iter().flat_map(|words| words.iter().enumerate()) {
        is_program |= position == 0;
        let found = if word.is_redirected {
            if word.is_nested() {
                Check::Unknown
            } else {
                continue;
            }
        } else if is_program {
            if is_assignment(word) || !word.is_unknown && PREFIXES.contains(&word.text.as_str()) {
                continue;
            }
            is_program = false;
            is_shell = Path::new(&word.text)
                .file_name()
                .is_some_and(|name| SHELLS.iter().any(|shell| name == *shell));
            match program_works(word, host, copies, &mut needed) {
                // Without a later program, the rest may still make sense. That does not apply to
                // files of the user.
                Check::Missing if result.is_some() => {
                    if argument_works(word, host, copies, &mut needed) {
                        Check::Unknown
                    } else {
                        Check::Missing
                    }
                }
                found => found,
            }
        } else if !argument_works(word, host, copies, &mut needed) {
            Check::Missing
        } else if word.is_nested()
            || is_shell && word.text.starts_with('-') && word.text.ends_with('c')
        {
            // More commands
            Check::Unknown
        } else {
            Check::Works
        };
        if found == Check::Missing {
            return Check::Missing;
        }
        if result != Some(Check::Unknown) {
            result = Some(found);
        }
    }
    if needed.iter().all(|path| copies.add(path)) {
        result.unwrap_or(Check::Unknown)
    } else {
        Check::Missing
    }
}

fn program_works(word: &Word, host: &Host, copies: &Copies, needed: &mut Vec<PathBuf>) -> Check {
    let text = word.text.as_str();
    if word.is_unknown || !word.in_home && (text.starts_with('-') || KEYWORDS.contains(&text)) {
        return Check::Unknown;
    }
    let path = if word.in_home {
        let Some(path) = host.in_home(Path::new(text)) else {
            return Check::Missing;
        };
        path
    } else if text.contains('/') {
        PathBuf::from(text)
    } else if STARTERS.contains(&text) && host.programs.has(OsStr::new(text)) {
        return Check::Unknown;
    } else {
        return (BUILTIN.contains(&text) || host.programs.has(OsStr::new(text))).into();
    };
    if path.is_relative() {
        // This depends on the folder.
        return Check::Unknown;
    }
    if host.programs.contains(&path) {
        return Check::Works;
    }
    match host.find(&path, copies) {
        Some(Place::Visible(real)) => host.runs(&real, 0),
        Some(Place::Store(path)) => {
            let works = copies.runs(&path);
            needed.push(path);
            works
        }
        None => Check::Missing,
    }
}

/// Only complains about files that the command probably reads. Some programs would report a missing
/// one in the same way as something that Claude must not do.
fn argument_works(word: &Word, host: &Host, copies: &Copies, needed: &mut Vec<PathBuf>) -> bool {
    if word.is_unknown || word.in_home && word.text.is_empty() {
        // Often just the home folder itself
        return true;
    }
    let path = PathBuf::from(&word.text);
    let path = if word.in_home {
        let Some(path) = host.in_home(&path) else {
            return false;
        };
        path
    } else {
        path
    };
    match host.find(&path, copies) {
        Some(Place::Visible(_)) => true,
        Some(Place::Store(path)) => {
            needed.push(path);
            true
        }
        None => !path.starts_with(host.home),
    }
}

impl Host<'_> {
    /// Whether an absolute path of the host leads to the same file in the VM. Files in the store do
    /// not count, because the VM only has some of them.
    pub fn sees(&self, path: &Path) -> bool {
        self.real(path).is_some()
    }

    fn real(&self, path: &Path) -> Option<PathBuf> {
        // A link may lead somewhere else.
        let real = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        self.visible
            .iter()
            .any(|folder| real.starts_with(folder))
            .then_some(real)
    }

    /// Links to the store only count if they name it themselves. In a chain, the VM may lack a link
    /// in the middle.
    fn find(&self, path: &Path, copies: &Copies) -> Option<Place> {
        if copies.contains(path) {
            return Some(Place::Store(path.to_owned()));
        }
        if let Some(real) = self.real(path) {
            return Some(Place::Visible(real));
        }
        let folder = self
            .visible
            .iter()
            .find(|folder| path.starts_with(folder))?;
        let mut parts = path.strip_prefix(folder).ok()?.components();
        let mut link = folder.clone();
        while !link.is_symlink() {
            link.push(parts.next()?);
        }
        let mut path = fs::read_link(link).ok()?;
        // Unlike `join`, this adds no slash if nothing is left.
        path.extend(parts);
        copies.contains(&path).then_some(Place::Store(path))
    }

    /// The path for one in the home folder. Of that, the VM only has Claude's state.
    fn in_home(&self, path: &Path) -> Option<PathBuf> {
        if let Ok(rest) = path.strip_prefix(".claude") {
            return Some(self.state.join(rest));
        }
        let path = self.home.join(path);
        path.starts_with(self.state).then_some(path)
    }

    /// Whether the VM has the interpreter of a file that it sees.
    fn runs(&self, file: &Path, depth: usize) -> Check {
        let Some(start) = script::start(file) else {
            // It does not work on the host either.
            return Check::Works;
        };
        match script::interpreter(&start) {
            Interpreter::None => Check::Works,
            Interpreter::MacOs => Check::Missing,
            Interpreter::Unknown => Check::Unknown,
            Interpreter::Name(name) => self.programs.has(OsStr::new(&name)).into(),
            Interpreter::Path(path) if self.programs.contains(&path) => Check::Works,
            Interpreter::Path(path) => match self.real(&path) {
                Some(real) if depth < MAX_INTERPRETERS => self.runs(&real, depth + 1),
                _ => Check::Missing,
            },
        }
    }
}

/// Splits text into commands, and these into words. Operators such as pipes are left out.
fn split(text: &str, host: &Host) -> Vec<Vec<Word>> {
    let mut commands = Vec::new();
    let mut word: Option<Word> = None;
    let mut redirected = false;
    let mut rest = text;
    let mut quoted = false;
    while let Some(next) = rest.chars().next() {
        let mut length = next.len_utf8();
        match next {
            '\'' if !quoted => {
                let word = word.get_or_insert_default();
                let inner = rest.get(1..).unwrap_or_default();
                let (text, _) = inner.split_once('\'').unwrap_or((inner, ""));
                word.text.push_str(text);
                length = text.len() + 2;
            }
            '"' => {
                word.get_or_insert_default();
                quoted = !quoted;
            }
            '\\' => {
                let escaped = rest.chars().nth(1);
                // The command goes on in the next line.
                if escaped != Some('\n') {
                    word.get_or_insert_default().text.extend(escaped);
                }
                length += escaped.map_or(0, char::len_utf8);
            }
            '~' if !quoted && word.is_none() => {
                let (start, used) = home(rest);
                word = Some(start);
                length = used;
            }
            '$' => {
                let word = word.get_or_insert_default();
                let (name, used) = variable(rest);
                length = used;
                let is_first = word.text.is_empty() && !word.in_home;
                match name {
                    "HOME" if is_first => {
                        word.in_home = true;
                        if rest.get(used..).is_some_and(|rest| rest.starts_with('/')) {
                            length += 1;
                        } else if rest.get(used..).is_some_and(|rest| rest.starts_with("\"/")) {
                            quoted = !quoted;
                            length += 2;
                        }
                    }
                    "CLAUDE_PROJECT_DIR" if is_first => {
                        word.text.push_str(&host.project.to_string_lossy());
                    }
                    "CLAUDE_CONFIG_DIR" if is_first => {
                        word.text.push_str(&host.state.to_string_lossy());
                    }
                    _ => {
                        word.is_unknown = true;
                        if rest.starts_with("$((") {
                            // A calculation
                            word.text.push('(');
                        }
                    }
                }
            }
            '`' => {
                let word = word.get_or_insert_default();
                word.is_unknown = true;
                word.text.push(next);
            }
            _ if quoted => word.get_or_insert_default().text.push(next),
            // A comment
            '#' if word.is_none() => length = rest.find('\n').unwrap_or(rest.len()),
            _ if next.is_whitespace() => {
                finish(&mut commands, &mut word, &mut redirected);
                if next == '\n' {
                    commands.push(Vec::new());
                }
            }
            '<' | '>' => {
                // The number of a file, as in "2>"
                if word
                    .as_ref()
                    .is_some_and(|word| word.text.parse::<u32>().is_ok())
                {
                    word = None;
                }
                finish(&mut commands, &mut word, &mut redirected);
                redirected = true;
            }
            '&' if redirected => {}
            '|' | '&' | ';' | '(' | ')' => {
                finish(&mut commands, &mut word, &mut redirected);
                redirected = false;
                if commands.iter().all(Vec::is_empty) {
                    // A group, which is too complicated
                    return Vec::new();
                }
                commands.push(Vec::new());
            }
            _ => word.get_or_insert_default().text.push(next),
        }
        rest = rest.get(length..).unwrap_or_default();
    }
    finish(&mut commands, &mut word, &mut redirected);
    commands
}

/// Adds the word to the last command.
fn finish(commands: &mut Vec<Vec<Word>>, word: &mut Option<Word>, redirected: &mut bool) {
    if let Some(mut word) = word.take() {
        word.is_redirected = std::mem::take(redirected);
        match commands.last_mut() {
            Some(words) => words.push(word),
            None => commands.push(vec![word]),
        }
    }
}

/// A word that starts with "~", and how much of the text belongs to that.
fn home(text: &str) -> (Word, usize) {
    let after = text.get(1..).unwrap_or_default();
    // "~name" is the home folder of somebody else.
    let is_unknown = after.starts_with(|c: char| c.is_alphanumeric());
    let word = Word {
        in_home: !is_unknown,
        is_unknown,
        ..Word::default()
    };
    (word, if after.starts_with('/') { 2 } else { 1 })
}

/// The name of the variable at the start of the text, and how long this is. The name is empty if it
/// is something more complicated.
fn variable(text: &str) -> (&str, usize) {
    let after = text.get(1..).unwrap_or_default();
    if let Some(inner) = after.strip_prefix('{') {
        return match inner.split_once('}') {
            Some((name, _)) => (name, name.len() + 3),
            None => ("", text.len()),
        };
    }
    let end = after
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(after.len());
    (after.get(..end).unwrap_or_default(), end + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    const PROGRAMS: &str =
        "/usr/bin/bash\n/usr/bin/cat\n/usr/bin/jq\n/usr/bin/timeout\n/usr/local/bin/claude\n";

    fn check(command: &str) -> Check {
        let programs = Programs::new(PROGRAMS);
        let visible = ["/Users/me/project".into(), "/Users/me/state".into()];
        let host = Host {
            home: Path::new("/Users/me"),
            project: Path::new("/Users/me/project"),
            state: Path::new("/Users/me/state"),
            visible: &visible,
            caches: &[],
            programs: &programs,
        };
        works(command, &host, &mut Copies::new(&programs))
    }

    #[test]
    fn commands_that_work_in_the_vm() {
        for command in [
            "jq -r .model",
            "jq -r '.a | \"x\"' | cat > /tmp/log",
            "jq . 2>&1 | A=1 cat && jq . &> /dev/null",
            "set -e\njq . \\\n  | \\\n  cat",
            "/usr/bin/env bash x",
            "A=1 B=\"$x\" jq .",
            "echo hi > ~/file",
            "echo hi 2>> /Users/me/file; true",
            "# don't ask\njq . # nor here",
            "shopt -s nullglob; jq .",
            "input=$(jq .); echo \"$input\"",
            "exec 2> /dev/null; jq .",
            "~/.claude/hook.sh",
            "\"$HOME\"/.claude/hook.sh",
            "bash \"$HOME/.claude/hook with space.sh\"",
            "~/state/hook.sh",
            "$HOME/state/hook.sh --flag",
            "\"$CLAUDE_PROJECT_DIR\"/.claude/hooks/x.sh",
            "$CLAUDE_CONFIG_DIR/x.sh",
            "/Users/me/state/x.sh",
            "bash /Users/me/project/x.sh /etc/hosts",
            "cd ~",
        ] {
            assert_eq!(check(command), Check::Works, "{command}");
        }
    }

    #[test]
    fn commands_that_are_too_complicated() {
        for command in [
            "if true; then echo; fi",
            "{ echo a; }",
            "(cd /; echo)",
            "$UNKNOWN x",
            "input=\"$(jq -r \".a b\")\"; echo",
            "input=`cat a b`; echo",
            "count=$((1 + 2)); echo",
            "command -v jq > /dev/null || exit 0; jq .",
            "env -i jq .",
            "./hook.sh",
            // Later programs
            "set -e; python3 guard.py",
            "set -e\npython3 guard.py",
            "cat | python3 guard.py",
            "cat | /usr/bin/python3 guard.py",
            "cat < /dev/null | env A=1 python3 guard.py",
            "jq . && python3 guard.py",
            "jq . || python3 guard.py",
            "jq . & python3 guard.py",
            "input=$(cat); echo \"$input\" | python3 guard.py",
            "cat | $GUARD",
            "cat | if true; then python3 guard.py; fi",
            // Programs in arguments
            "echo \"$(python3 guard.py)\"",
            "jq . <<< \"$(python3 guard.py)\"",
            "cat <(python3 guard.py)",
            "timeout 5 python3 guard.py",
            "/bin/bash -c 'python3 guard.py'",
            "bash -ec 'python3 guard.py'",
            "# nothing",
            "",
        ] {
            assert_eq!(check(command), Check::Unknown, "{command}");
        }
    }

    #[test]
    fn scripts_need_their_interpreter() {
        let folder = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        let state = home.join(".claude");
        fs::create_dir(&state).unwrap();
        let programs = Programs::new(PROGRAMS);
        let host = Host {
            home: &home,
            project: &home.join("project"),
            state: &state,
            visible: std::slice::from_ref(&state),
            caches: &[],
            programs: &programs,
        };
        for (start, expected) in [
            ("#!/bin/bash\n", Check::Works),
            ("#!/usr/bin/env bash\n", Check::Works),
            ("#!/usr/bin/env -S bash -e\n", Check::Works),
            ("echo\n", Check::Works),
            ("#!/usr/bin/env python3\n", Check::Missing),
            ("#!/usr/bin/python3\n", Check::Missing),
            ("#!/opt/homebrew/bin/bash\n", Check::Missing),
            // Only those in the store are adapted.
            ("#!/nix/store/x/bin/bash\n", Check::Missing),
            ("#!/usr/bin/env -i bash\n", Check::Unknown),
        ] {
            fs::write(state.join("x"), start).unwrap();
            let mut copies = Copies::new(&programs);
            assert_eq!(
                works("~/.claude/x", &host, &mut copies),
                expected,
                "{start}"
            );
            // Here the interpreter is known.
            let command = "bash ~/.claude/x";
            assert_eq!(works(command, &host, &mut copies), Check::Works, "{start}");
        }
        fs::write(state.join("x"), b"\xcf\xfa\xed\xfe").unwrap();
        let mut copies = Copies::new(&programs);
        assert_eq!(works("~/.claude/x", &host, &mut copies), Check::Missing);
        // A script that is its own interpreter
        fs::write(state.join("x"), format!("#!{}/x\n", state.display())).unwrap();
        assert_eq!(works("~/.claude/x", &host, &mut copies), Check::Missing);
    }

    #[test]
    fn links_to_the_store_have_to_name_it() {
        let folder = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(folder.path()).unwrap();
        let store = home.join("store");
        let state = home.join(".claude");
        for path in ["store/a/bin", ".claude/bin", "dotfiles"] {
            fs::create_dir_all(home.join(path)).unwrap();
        }
        let script = store.join("a/bin/x.sh");
        fs::write(&script, "#!/bin/bash\n").unwrap();
        symlink(&script, state.join("bin/x.sh")).unwrap();
        symlink(store.join("a"), state.join("package")).unwrap();
        symlink(&script, home.join("dotfiles/x.sh")).unwrap();
        symlink(home.join("dotfiles/x.sh"), state.join("bin/chain.sh")).unwrap();

        let programs = Programs::new(PROGRAMS);
        let host = Host {
            home: &home,
            project: &home.join("project"),
            state: &state,
            visible: std::slice::from_ref(&state),
            caches: &[],
            programs: &programs,
        };
        for (path, expected) in [
            ("bin/x.sh", Check::Works),
            ("package/bin/x.sh", Check::Works),
            ("bin/chain.sh", Check::Missing),
        ] {
            for command in [
                format!("~/.claude/{path}"),
                format!("bash ~/.claude/{path}"),
            ] {
                let mut copies = Copies::of(&store, &programs);
                assert_eq!(works(&command, &host, &mut copies), expected, "{command}");
                let files: Vec<_> = copies
                    .into_files()
                    .map(|file| file.target.into_os_string())
                    .collect();
                let expected = (expected == Check::Works).then(|| script.clone().into_os_string());
                assert_eq!(files, Vec::from_iter(expected), "{command}");
            }
        }
    }

    #[test]
    fn commands_that_only_work_on_the_host() {
        for command in [
            "osascript -e 'beep'",
            "exec say hi",
            "input=$(say hi); echo",
            "/usr/bin/say hi",
            "/opt/homebrew/bin/jq .",
            "/usr/bin/env python3 -c x",
            "~/bin/hook.sh",
            "$HOME/bin/hook.sh",
            "~/project/hook.sh",
            "/Users/me/bin/hook.sh",
            "bash /Users/me/bin/hook.sh",
            "bash '/Users/me/bin/hook with space.sh'",
            "bash ~/bin/hook.sh",
            "cat | ~/bin/hook.sh",
            "python3 guard.py | cat",
            "/nix/store/missing/bin/x",
            "bash /nix/store/missing/x.sh",
        ] {
            assert_eq!(check(command), Check::Missing, "{command}");
        }
    }
}
