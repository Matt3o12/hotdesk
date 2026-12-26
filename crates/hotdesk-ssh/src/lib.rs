//! Builds the ssh command that runs a program in the VM.
//!
//! The connection goes through a Unix socket that only the user can open, so there is no key
//! and nothing to verify. Nothing of the user's own SSH setup is read, used or changed.

use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Result, ensure};

/// Linux does not start a program with a longer argument. ssh passes on the whole command as
/// one.
const MAX_SCRIPT: usize = (128 << 10) - 1;

/// The SSH server ignores what comes after these.
const MAX_VARIABLES: usize = 128;

/// Exists in the VM if the program has ended with 255 by itself.
const ENDED: &str = "/tmp/.hotdesk-exit-255";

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
    pub command: Vec<OsString>,
    /// Where it starts. Otherwise in the user's home folder.
    pub folder: Option<PathBuf>,
    /// Set in the VM. The values do not show up in the list of processes. ssh itself sees them
    /// too, so this is not the place for variables that mean something to it, such as `HOME`.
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
        // Linux has the same limit for a variable, which also contains its name.
        ensure!(
            name.len() + value.len() < MAX_SCRIPT,
            "the environment variable {name} is too long for the VM"
        );
    }
    Ok(())
}

impl Connection {
    /// The exit status of the command is that of the program. ssh uses 255 for its own errors,
    /// so this one can mean two things. [`Connection::check_ended`] tells them apart.
    ///
    /// The file `connected` is created once the login has succeeded.
    pub fn command(&self, program: &Program, connected: &Path) -> Result<Command> {
        let script = remote_script(
            &program.command,
            program.folder.as_deref(),
            program.terminal,
        );
        ensure!(
            script.len() <= MAX_SCRIPT,
            "the arguments are too long: {} bytes, and {MAX_SCRIPT} are possible",
            script.len()
        );

        check_variables(&program.environment)?;

        let mut command = self.ssh();
        command
            .args(["-o", "PermitLocalCommand=yes"])
            .arg("-o")
            .arg(join([
                "LocalCommand=: > ".as_ref(),
                &literal(connected.as_os_str()),
            ]))
            .arg(if program.terminal { "-tt" } else { "-T" });
        for (name, value) in &program.environment {
            command
                .env(name, value)
                .args(["-o", &format!("SendEnv={name}")]);
        }
        command.arg(self.destination()).arg("--").arg(script);
        Ok(command)
    }

    /// After a status of 255: this command succeeds if it came from the program. Otherwise the
    /// connection was lost, and the program may still run.
    pub fn check_ended(&self) -> Command {
        self.script(format!("test -e {ENDED}").as_ref())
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

/// ssh passes on a single string, which a shell in the VM interprets.
///
/// That shell stays until the program has ended. If a signal ended it, ssh would only say that
/// something went wrong, while the shell turns it into the usual status of 128 plus the signal.
///
/// In a terminal, a program can stop itself, usually after Ctrl-Z, and expects a shell where the user
/// can continue it. There is none, so it continues at once. This needs Bash with job control, which
/// also keeps Ctrl-C away from the shell. Otherwise, the shell has to survive that itself.
fn remote_script(command: &[OsString], folder: Option<&Path>, terminal: bool) -> OsString {
    let mut script = OsString::from(if terminal {
        "set -m;"
    } else {
        "trap : INT QUIT;"
    });
    if let Some(folder) = folder {
        script.push(" cd -- ");
        script.push(quote(folder.as_os_str()));
        script.push(" || exit 1;");
    }
    for argument in command {
        script.push(" ");
        script.push(quote(argument));
    }
    script.push("; status=$?; ");
    if terminal {
        script.push("while [ -n \"$(jobs -s)\" ]; do fg > /dev/null; status=$?; done; ");
    }
    script.push("[ $status != 255 ] || : > ");
    script.push(ENDED);
    script.push("; exit $status");
    script
}

/// Quotes a string so that a POSIX shell reads it as a single, unchanged word.
pub fn quote(text: &OsStr) -> OsString {
    replace(text, b'\'', b"'\\''", "'")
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
            .arg(remote_script(&command, Some(Path::new("/")), false))
            .output()
            .unwrap();
        let expected: Vec<u8> = arguments
            .iter()
            .flat_map(|argument| argument.as_bytes().iter().copied().chain([0]))
            .collect();
        assert_eq!(output.stdout, expected);
    }

    #[test]
    fn exit_status_survives_the_shell() {
        let status = |script: &str| {
            let command = ["sh", "-c", script].map(OsString::from);
            Command::new("sh")
                .arg("-c")
                .arg(remote_script(&command, None, false))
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
            .command(&program, Path::new("/connected"))
            .unwrap();
        let arguments: Vec<_> = command.get_args().filter_map(OsStr::to_str).collect();
        assert!(arguments.contains(&"SendEnv=TOKEN"));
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
            let result = connection.command(&program, Path::new("/connected"));
            result.err().map(|error| error.to_string())
        };
        let many = |count| (0..count).map(|n| (format!("A{n}"), "1".into())).collect();
        assert_eq!(error(many(128)), None);
        assert!(error(many(129)).unwrap().contains("129 environment"));
        let message = error(vec![("LONG".into(), "secret".repeat(30_000).into())]).unwrap();
        assert!(message.contains("LONG is too long"), "{message}");
        assert!(!message.contains("secret"));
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
            connection.command(&program, Path::new("/connected"))
        };
        assert!(result(120 << 10).is_ok());
        let error = result(128 << 10).unwrap_err().to_string();
        assert!(error.contains("too long"), "{error}");
    }
}
