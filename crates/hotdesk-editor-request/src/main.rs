//! What `EDITOR` is in the VM. It lets the user edit the file on the host, or starts `vi` if that is not possible.

use std::{
    env,
    ffi::OsString,
    fmt::Display,
    fs::{self, File},
    io::{Error, ErrorKind, Read, Write},
    os::unix::{ffi::OsStrExt, net::UnixStream, process::CommandExt},
    path::{Path, PathBuf, absolute},
    process::{Command, ExitCode},
    thread::sleep,
    time::{Duration, Instant},
};

use hotdesk_editor_request::{Answer, MAX_SIZE, Request, SOCKET, WRITTEN};
use hotdesk_notice::notice;

/// The socket appears shortly after the first program.
const SOCKET_LIMIT: Duration = Duration::from_secs(5);

/// With the value `debug`, the program says what it does.
const LOG: &str = "HOTDESK_EDITOR_LOG";

/// How the program has to go on
enum Outcome {
    Done,
    /// The editor of the VM has to open the file, for this reason.
    UseOwn(String),
    Failed(String),
}

fn main() -> ExitCode {
    let arguments: Vec<OsString> = env::args_os().skip(1).collect();
    let outcome = match (&arguments[..], env::var_os(SOCKET)) {
        ([], _) => use_own("no file was given"),
        ([_, _, ..], _) => use_own("there is more than one argument"),
        ([file], _) if matches!(file.as_bytes(), [b'-' | b'+', ..] | []) => {
            use_own("the argument is an option and no file")
        }
        (_, None) => use_own(format!(
            "{SOCKET} is not set, for example because the session has no terminal"
        )),
        ([file], Some(socket)) => edit(Path::new(file), Path::new(&socket)),
    };
    match outcome {
        Outcome::Done => ExitCode::SUCCESS,
        Outcome::UseOwn(reason) => {
            log(format!("starting vi in the VM: {reason}"));
            let error = Command::new("vi").args(&arguments).exec();
            fail(format!("cannot start vi: {error}"))
        }
        Outcome::Failed(message) => fail(message),
    }
}

fn use_own(reason: impl Into<String>) -> Outcome {
    Outcome::UseOwn(reason.into())
}

fn fail(message: impl Display) -> ExitCode {
    notice(message);
    ExitCode::FAILURE
}

fn log(message: impl Display) {
    if env::var_os(LOG).is_some_and(|level| level == "debug") {
        notice(format!("debug: {message}"));
    }
}

fn edit(file: &Path, socket: &Path) -> Outcome {
    let path = match absolute(file) {
        Ok(path) => path,
        Err(error) => return use_own(error.to_string()),
    };
    let content = match read(file) {
        Ok(content) => content,
        Err(reason) => return Outcome::UseOwn(reason),
    };
    let mut host = match connect(socket) {
        Ok(host) => host,
        Err(error) => return use_own(format!("there is no connection to the host: {error}")),
    };
    log(format!("asking the host to open {}", path.display()));
    match ask(&mut host, path, content.as_deref()) {
        Ok(Answer::Unchanged) => {
            log("the user has changed nothing");
            Outcome::Done
        }
        Ok(Answer::Changed(content)) => match fs::write(file, content) {
            Ok(()) => {
                // Otherwise, the user would get to know about a version that nobody needs.
                let _ = host.write_all(&[WRITTEN]);
                log("the new version is saved");
                Outcome::Done
            }
            Err(error) => Outcome::Failed(format!(
                "cannot save {}: {error}. hotdesk keeps your version on the host and says where at the end of the session",
                file.display()
            )),
        },
        Ok(Answer::UseVi) => use_own(
            "hotdesk cannot show the dialog, because the terminal does not support it or the window is too small",
        ),
        Ok(answer) => Outcome::Failed(
            match answer {
                Answer::Busy => {
                    "a file is already open, or hotdesk asks something in this terminal"
                }
                Answer::Declined => "the file was not opened",
                Answer::Expired => "the file was not opened, because nobody has answered",
                Answer::NoEditor => "the editor was not found on the host",
                _ => "the editor has failed, so nothing was changed",
            }
            .to_owned(),
        ),
        Err(error) => Outcome::Failed(format!("the connection to the host has failed: {error}")),
    }
}

/// None if there is no such file yet. It fails with a reason for everything that only the editor in the VM can open.
fn read(file: &Path) -> Result<Option<Vec<u8>>, String> {
    let cannot_read = |error: Error| format!("the file cannot be read: {error}");
    let too_large = || format!("the file is larger than {} MB", MAX_SIZE / 1_000_000);
    match fs::metadata(file) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(cannot_read(error)),
        Ok(metadata) if !metadata.is_file() => return Err("this is no regular file".to_owned()),
        Ok(metadata) if metadata.len() > MAX_SIZE => return Err(too_large()),
        Ok(_) => {}
    }
    let mut content = Vec::new();
    // It can grow in the meantime.
    let file = File::open(file).map_err(cannot_read)?;
    file.take(MAX_SIZE + 1)
        .read_to_end(&mut content)
        .map_err(cannot_read)?;
    if content.len() as u64 > MAX_SIZE {
        return Err(too_large());
    }
    Ok(Some(content))
}

fn connect(socket: &Path) -> Result<UnixStream, Error> {
    let end = Instant::now() + SOCKET_LIMIT;
    loop {
        match UnixStream::connect(socket) {
            Err(error) if error.kind() == ErrorKind::NotFound && Instant::now() < end => {
                sleep(Duration::from_millis(20));
            }
            result => return result,
        }
    }
}

fn ask(host: &mut UnixStream, path: PathBuf, content: Option<&[u8]>) -> std::io::Result<Answer> {
    let size = content.map(|content| content.len() as u64);
    Request { path, size }.write(&mut *host)?;
    match Answer::read(&mut *host)? {
        Answer::Send => {
            host.write_all(content.unwrap_or_default())?;
            Answer::read(host)
        }
        answer => Ok(answer),
    }
}
