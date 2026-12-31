//! Builds the ssh command that runs a program in the VM.
//!
//! The connection goes through a Unix socket that only the user can open, so there is no key
//! and nothing to verify. Nothing of the user's own SSH setup is read, used or changed.

#[cfg(test)]
mod integration;

use std::{
    ffi::{OsStr, OsString},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use rustix::process::{Pid, Signal, kill_process};

/// Linux does not start a program with a longer argument. ssh passes on the whole command as
/// one.
const MAX_SCRIPT: usize = (128 << 10) - 1;

/// The SSH server ignores what comes after these.
const MAX_VARIABLES: usize = 128;

/// Comes before the name of each variable on the way to the VM. ssh, and the programs and libraries that it uses, know many
/// variables, and some of them make a program load code or write files. They know none that starts like this, so nothing
/// that a project sets means something to them.
const PREFIX: &str = "FOR_THE_VM_";

/// Followed by the ID of a program. Exists in the VM if that program has ended with 255 by itself.
const ENDED: &str = "/tmp/.hotdesk-exit-255";

/// How ssh reports its own errors.
pub const SSH_ERROR: u8 = 255;

/// How to reach the VM.
#[derive(Debug, Clone)]
pub struct Connection {
    pub ssh: PathBuf,
    /// The helper `hotdesk-connect`.
    pub connect: PathBuf,
    pub socket: PathBuf,
    /// What the helper has to send before the connection leads to the VM, if anything.
    pub greeting: Option<String>,
    pub user: String,
}

/// What to run in the VM.
#[derive(Debug, Clone, Default)]
pub struct Program {
    /// Tells it apart from others in the same VM. Letters and digits, or empty for the main one
    pub id: String,
    pub command: Vec<OsString>,
    /// Where it starts. Otherwise in the user's home folder.
    pub folder: Option<PathBuf>,
    /// Set in the VM. The values do not show up in the list of processes of the host, and no program there gets them under
    /// these names.
    pub environment: Vec<(String, OsString)>,
    /// Whether the program gets a terminal, or plain pipes that keep its output unchanged.
    pub terminal: bool,
}

/// Whether a program can get all of these variables. [`Connection::command`] fails otherwise.
pub fn check_variables(variables: &[(String, OsString)]) -> Result<()> {
    ensure!(
        variables.len() <= MAX_VARIABLES,
        "the VM would get {} environment variables, and {MAX_VARIABLES} are possible",
        variables.len()
    );
    for (name, value) in variables {
        ensure!(
            is_plain(name),
            "the environment variable {name:?} has an unusual name"
        );
        ensure!(
            value.len() <= max_value(name),
            "the environment variable {name} is too long for the VM"
        );
    }
    Ok(())
}

/// The length that the value of a variable can have. Linux has the same limit for a variable as for an argument, and this
/// one also contains the name.
pub fn max_value(name: &str) -> usize {
    (MAX_SCRIPT - "=".len()).saturating_sub(PREFIX.len() + name.len())
}

/// Whether every shell accepts it as the name of a variable. ssh would take some other characters for a pattern.
pub fn is_plain(name: &str) -> bool {
    !name.starts_with(|c: char| c.is_ascii_digit())
        && !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl Connection {
    /// The exit status of the command is that of the program. ssh uses 255 for its own errors,
    /// so this one can mean two things. [`Connection::check_ended`] tells them apart.
    ///
    /// The file `connected` is created once the login has succeeded, if somebody wants to know that.
    pub fn command(&self, program: &Program, connected: Option<&Path>) -> Result<Command> {
        let script = remote_script(program);
        ensure!(
            script.len() <= MAX_SCRIPT,
            "the arguments are too long: {} bytes, and {MAX_SCRIPT} are possible",
            script.len()
        );

        check_variables(&program.environment)?;

        let mut command = self.ssh();
        if let Some(connected) = connected {
            command
                .args(["-o", "PermitLocalCommand=yes"])
                .arg("-o")
                .arg(join([
                    "LocalCommand=: > ".as_ref(),
                    &literal(connected.as_os_str()),
                ]));
        }
        command.arg(if program.terminal { "-tt" } else { "-T" });
        for (name, value) in &program.environment {
            command
                .env(format!("{PREFIX}{name}"), value)
                .args(["-o", &format!("SendEnv={PREFIX}{name}")]);
        }
        command.arg(self.destination()).arg("--").arg(script);
        Ok(command)
    }

    /// After a status of 255: this command succeeds if it came from the program. Otherwise the
    /// connection was lost, and the program may still run.
    pub fn check_ended(&self, program: &Program) -> Command {
        self.script(format!("test -e {ENDED}{}", program.id).as_ref())
    }

    /// Sends a signal to a program without a terminal, and to everything that it has started in its group. Otherwise, it
    /// would go on when its connection ends. The program needs an ID.
    pub fn signal(&self, program: &Program, signal: i32) -> Command {
        // The oldest process with the ID is the shell of the program, which leads the group. If that has ended, this script
        // only finds itself.
        let id = &program.id;
        self.script(format!("kill -{signal} -- -$(pgrep -o -f {ENDED}{id})").as_ref())
    }

    /// Runs a script for a POSIX shell, without a terminal.
    pub fn script(&self, script: &OsStr) -> Command {
        let mut command = self.ssh();
        command
            .arg("-T")
            .arg(self.destination())
            .arg("--")
            .arg(script);
        command
    }

    /// Programs of this user in the VM can connect to a socket of the host, for as long as this runs. It ends together with
    /// its standard input. `remote` is the path of a new socket in the VM, and `socket` the name of the one in the folder.
    pub fn share(&self, remote: &str, folder: &Path, socket: &str) -> Command {
        let mut command = self.ssh();
        command
            .args(["-o", "ExitOnForwardFailure=yes", "-R"])
            // With a relative path, nothing in the name of the folder means something to ssh.
            .arg(format!("{remote}:./{socket}"))
            .current_dir(folder)
            .arg("-T")
            .arg(self.destination())
            .args(["--", "cat > /dev/null"])
            // Signals of the terminal should not reach it.
            .process_group(0)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn destination(&self) -> String {
        format!("{}@vm", self.user)
    }

    /// What all connections have in common.
    fn ssh(&self) -> Command {
        let mut connect = join([
            "ProxyCommand=".as_ref(),
            &literal(self.connect.as_os_str()),
            " ".as_ref(),
            &literal(self.socket.as_os_str()),
        ]);
        if let Some(greeting) = &self.greeting {
            connect.push(" ");
            connect.push(literal(greeting.as_ref()));
        }
        let mut command = Command::new(&self.ssh);
        command
            // No configuration, neither the user's nor the system's.
            .args(["-F", "none"])
            .args(["-o", "BatchMode=yes"])
            .args(["-o", "IdentityAgent=none"])
            .args(["-o", "IdentityFile=none"])
            .args(["-o", "PreferredAuthentications=none"])
            .args(["-o", "StrictHostKeyChecking=no"])
            .args(["-o", "UserKnownHostsFile=/dev/null"])
            .args(["-o", "GlobalKnownHostsFile=/dev/null"])
            .args(["-o", "LogLevel=ERROR"])
            // Otherwise "~." at the start of a line would end the session.
            .args(["-o", "EscapeChar=none"])
            // Otherwise ssh holds back key presses, to hide from a network how someone types. This
            // connection never leaves the computer.
            .args(["-o", "ObscureKeystrokeTiming=no"])
            .args(["-o", "ProxyUseFdpass=yes"])
            .arg("-o")
            .arg(connect)
            // ssh runs commands on the host with this shell. The user's could be slow to start
            // or have another syntax.
            .env("SHELL", "/bin/sh")
            .env_remove("SSH_AUTH_SOCK");
        command
    }
}

/// The local end of the connection. Dropping it stops the process.
pub struct Client(pub Child);

impl Client {
    pub fn start(ssh: &mut Command) -> Result<Self> {
        let child = ssh.spawn();
        Ok(Self(child.with_context(|| {
            format!("cannot run {}", ssh.get_program().display())
        })?))
    }

    /// The result if the process has ended.
    pub fn exit(&mut self) -> Result<Option<ExitStatus>> {
        Ok(self.0.try_wait()?)
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Give ssh the chance to restore the terminal. Do not count on it: it may be suspended.
        let Some(pid) = i32::try_from(self.0.id()).ok().and_then(Pid::from_raw) else {
            return;
        };
        let end = Instant::now() + Duration::from_millis(500);
        while let Ok(None) = self.0.try_wait() {
            if Instant::now() > end {
                let _ = self.0.kill();
                let _ = self.0.wait();
                return;
            }
            let _ = kill_process(pid, Signal::TERM);
            sleep(Duration::from_millis(5));
        }
    }
}

/// The exit status of ssh, unless a signal has ended it.
pub fn code(status: ExitStatus) -> Option<u8> {
    status.code().and_then(|code| u8::try_from(code).ok())
}

/// For commands of which only the exit status matters
pub fn silent(command: &mut Command) -> &mut Command {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

/// ssh passes on a single string, which a shell in the VM interprets.
///
/// That shell stays until the program has ended. If a signal ended it, ssh would only say that
/// something went wrong, while the shell turns it into the usual status of 128 plus the signal.
///
/// In a terminal, a program can stop itself, usually after Ctrl-Z, and expects a shell where the user
/// can continue it. There is none, so it continues at once. This needs Bash with job control, which
/// also keeps Ctrl-C away from the shell. Otherwise, the shell has to survive that itself.
fn remote_script(program: &Program) -> OsString {
    let Program {
        id,
        command,
        folder,
        environment,
        terminal,
    } = program;
    let mut script = OsString::from(name_variables(environment));
    script.push(if *terminal {
        "set -m;"
    } else {
        "trap : INT QUIT;"
    });
    if let Some(folder) = folder {
        script.push(" cd -- ");
        script.push(quote(folder.as_os_str()));
        script.push(" 2> /dev/null || { printf '%s\\n' ");
        script.push(quote(&join([
            "hotdesk: the folder ".as_ref(),
            folder.as_os_str(),
            " cannot be used in the VM. A cache may cover it there".as_ref(),
        ])));
        script.push(" >&2; exit 1; };");
    }
    for argument in command {
        script.push(" ");
        script.push(quote(argument));
    }
    script.push("; status=$?; ");
    if *terminal {
        script.push("while [ -n \"$(jobs -s)\" ]; do fg > /dev/null; status=$?; done; ");
    }
    script.push("[ $status != 255 ] || : > ");
    script.push(ENDED);
    script.push(id);
    script.push("; exit $status");
    script
}

/// Quotes a string so that a POSIX shell reads it as a single, unchanged word.
pub fn quote(text: &OsStr) -> OsString {
    replace(text, b'\'', b"'\\''", "'")
}

/// Gives the variables their names, and starts the whole script again.
///
/// The shell cannot simply set them: some names belong to Bash, which would refuse them, change the value or even end the
/// script. A Bash that starts with them treats them in the usual way. It has an argument, so that it does not start again
/// itself, whatever the names are. It reads neither `~/.bashrc`, because the first one has already done that, nor the file
/// in `BASH_ENV`, which a shell that sshd starts does not read either. The values are never part of the script, and only for
/// a moment arguments of `env` in the VM.
fn name_variables(variables: &[(String, OsString)]) -> String {
    if variables.is_empty() {
        return String::new();
    }
    let all = format!("${{!{PREFIX}*}}");
    let mut script = format!("[ $# != 0 ] || {{ export -n {all}; exec env");
    for (name, _) in variables {
        script.extend([" ", name, "=\"$", PREFIX, name, "\""]);
    }
    script.push_str(" bash --norc -p -c \"$BASH_EXECUTION_STRING\" bash again; }; ");
    script
}

/// A line for a script. The command reads each word unchanged, whatever is in it. The command itself is code, so it has
/// to be fixed.
pub fn line(command: &'static str, words: &[&str]) -> String {
    let mut line = command.to_owned();
    for word in words {
        line.push(' ');
        line.push_str(&quote(word.as_ref()).to_string_lossy());
    }
    line.push('\n');
    line
}

/// Quotes a string for a shell command in one of ssh's options, where `%` is special.
fn literal(text: &OsStr) -> OsString {
    replace(&quote(text), b'%', b"%%", "")
}

fn replace(text: &OsStr, from: u8, to: &[u8], around: &str) -> OsString {
    let mut result = around.as_bytes().to_vec();
    for byte in text.as_bytes() {
        if *byte == from {
            result.extend(to);
        } else {
            result.push(*byte);
        }
    }
    result.extend(around.as_bytes());
    OsString::from_vec(result)
}

fn join<const N: usize>(parts: [&OsStr; N]) -> OsString {
    parts.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_survive_the_shell() {
        let arguments: Vec<OsString> = [
            "",
            " a  b ",
            "it's",
            "\"$HOME\" `id` $(id)",
            "two\nlines",
            "*",
            "~",
            "\\",
            "ä",
            "-n",
            "100%",
            "!!",
            "a;b&c|d",
        ]
        .map(OsString::from)
        .into_iter()
        .chain([OsString::from_vec(vec![0xff, b' ', 0xfe])])
        .collect();

        let mut command = vec!["printf".into(), "%s\\0".into()];
        command.extend(arguments.iter().cloned());
        let output = Command::new("sh")
            .arg("-c")
            .arg(remote_script(&Program {
                command,
                folder: Some("/".into()),
                ..Program::default()
            }))
            .output()
            .unwrap();
        let expected: Vec<u8> = arguments
            .iter()
            .flat_map(|argument| argument.as_bytes().iter().copied().chain([0]))
            .collect();
        assert_eq!(output.stdout, expected);
    }

    #[test]
    fn words_of_a_script_are_no_code() {
        let words = ["", "it's", "$(id) `id` $HOME", "a; b\n#"];
        let script = line("printf '%s|'", &words) + &line("printf", &["%s", "end"]);
        let output = Command::new("sh").args(["-c", &script]).output().unwrap();
        let expected = words.join("|") + "|end";
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
    }

    #[test]
    fn exit_status_survives_the_shell() {
        let status = |script: &str| {
            let program = Program {
                command: ["sh", "-c", script].map(OsString::from).into(),
                ..Program::default()
            };
            Command::new("sh")
                .arg("-c")
                .arg(remote_script(&program))
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .code()
        };
        assert_eq!(status("exit 0"), Some(0));
        assert_eq!(status("exit 42"), Some(42));
        assert_eq!(status("kill -KILL $$"), Some(137));
        assert_eq!(status("kill -INT $$"), Some(130));
    }

    #[test]
    fn values_are_not_part_of_the_arguments() {
        let connection = Connection {
            ssh: "ssh".into(),
            connect: "connect".into(),
            socket: "/50% off/it's.sock".into(),
            greeting: Some("HELLO 1".into()),
            user: "agent".into(),
        };
        let program = Program {
            command: vec!["true".into()],
            environment: vec![("TOKEN".into(), "secret".into())],
            ..Program::default()
        };
        let command = connection
            .command(&program, Some(Path::new("/connected")))
            .unwrap();
        let arguments: Vec<_> = command.get_args().filter_map(OsStr::to_str).collect();
        assert!(arguments.contains(&"SendEnv=FOR_THE_VM_TOKEN"));
        assert!(!arguments.iter().any(|a| a.contains("secret")));
        assert!(arguments.contains(&"ObscureKeystrokeTiming=no"));
        assert!(arguments.contains(&"ProxyCommand='connect' '/50%% off/it'\\''s.sock' 'HELLO 1'"));
    }

    #[test]
    fn variables_that_would_be_lost_are_refused() {
        let connection = Connection {
            ssh: "ssh".into(),
            connect: "connect".into(),
            socket: "/ssh.sock".into(),
            greeting: None,
            user: "agent".into(),
        };
        let error = |environment| {
            let program = Program {
                environment,
                ..Program::default()
            };
            let result = connection.command(&program, Some(Path::new("/connected")));
            result.err().map(|error| error.to_string())
        };
        let many = |count| (0..count).map(|n| (format!("A{n}"), "1".into())).collect();
        assert_eq!(error(many(128)), None);
        assert!(error(many(129)).unwrap().contains("129 environment"));
        let message = error(vec![("LONG".into(), "secret".repeat(30_000).into())]).unwrap();
        assert!(message.contains("LONG is too long"), "{message}");
        assert!(!message.contains("secret"));
        let longest = |length| vec![("LONG".into(), "a".repeat(length).into())];
        assert_eq!(error(longest(max_value("LONG"))), None);
        assert!(error(longest(max_value("LONG") + 1)).is_some());
        for name in ["", "1A", "A-B", "A B", "A*", "A=B", "A;id", "Ä"] {
            let message = error(vec![(name.into(), "1".into())]).unwrap();
            assert!(message.contains("unusual name"), "{message}");
        }
    }

    #[test]
    fn too_long_arguments_are_refused() {
        let connection = Connection {
            ssh: "ssh".into(),
            connect: "connect".into(),
            socket: "/ssh.sock".into(),
            greeting: None,
            user: "agent".into(),
        };
        let result = |length| {
            let program = Program {
                command: vec!["echo".into(), "a".repeat(length).into()],
                ..Program::default()
            };
            connection.command(&program, Some(Path::new("/connected")))
        };
        assert!(result(120 << 10).is_ok());
        let error = result(128 << 10).unwrap_err().to_string();
        assert!(error.contains("too long"), "{error}");
    }
}
