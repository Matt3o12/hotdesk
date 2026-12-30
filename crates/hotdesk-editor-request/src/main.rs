//! What `EDITOR` is in the VM. It lets the user edit the file on the host, or starts `vi` if that is not possible.

use std::{
    env,
    ffi::OsString,
    fmt::Display,
    fs::{self, File},
    io::{ErrorKind, Read, Write, stderr},
    os::unix::{ffi::OsStrExt, net::UnixStream, process::CommandExt},
    path::{Path, PathBuf, absolute},
    process::{Command, ExitCode},
    thread::sleep,
    time::{Duration, Instant},
};

use hotdesk_editor_request::{Answer, MAX_SIZE, Request, SOCKET, WRITTEN};

/// The socket appears shortly after the first program.
const SOCKET_LIMIT: Duration = Duration::from_secs(5);

/// How the program has to go on
enum Outcome {
    Done,
    UseVi,
    Failed(String),
}

fn main() -> ExitCode {
    let arguments: Vec<OsString> = env::args_os().skip(1).collect();
    let outcome = match (&arguments[..], env::var_os(SOCKET)) {
        ([file], Some(socket)) if !matches!(file.as_bytes(), [b'-' | b'+', ..] | []) => {
            edit(Path::new(file), Path::new(&socket))
        }
        _ => Outcome::UseVi,
    };
    match outcome {
        Outcome::Done => ExitCode::SUCCESS,
        Outcome::UseVi => {
            let error = Command::new("vi").args(arguments).exec();
            fail(format!("cannot start vi: {error}"))
        }
        Outcome::Failed(message) => fail(message),
    }
}

fn fail(message: impl Display) -> ExitCode {
    let _ = writeln!(stderr(), "hotdesk: {message}");
    ExitCode::FAILURE
}

fn edit(file: &Path, socket: &Path) -> Outcome {
    let (Ok(path), Ok(content)) = (absolute(file), read(file)) else {
        return Outcome::UseVi;
    };
    let Some(mut host) = connect(socket) else {
        return Outcome::UseVi;
    };
    match ask(&mut host, path, content.as_deref()) {
        Ok(Answer::Unchanged) => Outcome::Done,
        Ok(Answer::Changed(content)) => match fs::write(file, content) {
            Ok(()) => {
                // Otherwise, the user would get to know about a version that nobody needs.
                let _ = host.write_all(&[WRITTEN]);
                Outcome::Done
            }
            Err(error) => Outcome::Failed(format!(
                "cannot save {}: {error}. hotdesk keeps your version on the host and says where at the end of the session",
                file.display()
            )),
        },
        Ok(Answer::UseVi) => Outcome::UseVi,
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

/// None if there is no such file yet. It fails for everything that only the editor in the VM can open.
fn read(file: &Path) -> Result<Option<Vec<u8>>, ()> {
    match fs::metadata(file) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(metadata) if metadata.is_file() && metadata.len() <= MAX_SIZE => {}
        _ => return Err(()),
    }
    let mut content = Vec::new();
    // It can grow in the meantime.
    let file = File::open(file).map_err(|_| ())?;
    file.take(MAX_SIZE + 1)
        .read_to_end(&mut content)
        .map_err(|_| ())?;
    if content.len() as u64 > MAX_SIZE {
        return Err(());
    }
    Ok(Some(content))
}

fn connect(socket: &Path) -> Option<UnixStream> {
    let end = Instant::now() + SOCKET_LIMIT;
    loop {
        match UnixStream::connect(socket) {
            Ok(stream) => return Some(stream),
            Err(error) if error.kind() == ErrorKind::NotFound && Instant::now() < end => {
                sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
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
