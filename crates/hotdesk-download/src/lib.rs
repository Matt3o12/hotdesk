//! Fetches and unpacks files that nobody has checked yet.
//!
//! Programs do the work, so that hotdesk needs no code of its own for TLS, proxies and compression. What they produce
//! has a limit, and only gets to files that the caller has chosen. Whether the content is right is up to the caller.

use std::{
    fmt::{self, Display, Formatter},
    fs::File,
    io::{Read, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::sleep,
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use rustix::{
    event::{PollFd, PollFlags, poll},
    io::Errno,
};

/// Texts have a few kilobytes at most.
const MAX_TEXT: u64 = 1 << 20;
const MAX_TEXT_TIME: Duration = Duration::from_secs(60);

/// Even a slow connection is done then.
const MAX_TIME: Duration = Duration::from_hours(3);

/// How often the progress is shown, and how long a signal can take
const INTERVAL: Duration = Duration::from_millis(50);

/// Fetches files from the web. Tests have a server of their own instead of [`Programs`].
pub trait Fetch {
    /// Something short, such as the description of a version
    fn text(&self, url: &str, stopped: &dyn Fn() -> bool) -> Result<Vec<u8>>;
    /// Fails if there are more than `limit` bytes.
    fn file(&self, url: &str, target: &Path, limit: u64, progress: Progress) -> Result<()>;
    /// Where the programs for this are, so that another process can use the same ones
    fn paths(&self) -> Vec<&Path>;
}

/// The programs on the host
#[derive(Debug, Clone)]
pub struct Programs {
    pub curl: PathBuf,
    pub zstd: PathBuf,
}

/// How the caller takes part in work that can last for minutes
#[derive(Clone, Copy)]
pub struct Progress<'a> {
    /// Called often, with the number of bytes that are there
    pub done: &'a dyn Fn(u64),
    /// Work ends with an error soon after this returns true.
    pub stopped: &'a dyn Fn() -> bool,
}

/// The server has answered that there is no such file. The text is its address.
#[derive(Debug)]
pub struct Missing(pub String);

impl Display for Missing {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(f, "{} does not exist", self.0)
    }
}

impl std::error::Error for Missing {}

/// There was more than this number of bytes.
#[derive(Debug)]
struct TooLong(u64);

impl Display for TooLong {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        write!(f, "it is larger than expected, which are {} bytes", self.0)
    }
}

impl std::error::Error for TooLong {}

impl Fetch for Programs {
    fn text(&self, url: &str, stopped: &dyn Fn() -> bool) -> Result<Vec<u8>> {
        let progress = Progress {
            done: &|_| {},
            stopped,
        };
        let mut text = Vec::new();
        self.fetch(url, &mut text, MAX_TEXT, MAX_TEXT_TIME, progress)?;
        Ok(text)
    }

    fn file(&self, url: &str, target: &Path, limit: u64, progress: Progress) -> Result<()> {
        self.fetch(url, &mut create(target)?, limit, MAX_TIME, progress)
    }

    fn paths(&self) -> Vec<&Path> {
        vec![&self.curl, &self.zstd]
    }
}

impl Programs {
    /// `max_time` is for everything together.
    fn fetch(
        &self,
        url: &str,
        target: &mut dyn Write,
        limit: u64,
        max_time: Duration,
        progress: Progress,
    ) -> Result<()> {
        // Nobody can send the user somewhere that is less safe than what the caller has asked for.
        let protocol = match url.split_once("://") {
            Some((protocol @ ("http" | "https"), _)) => format!("={protocol}"),
            _ => bail!("{url} is not an address on the web"),
        };
        let mut curl = Command::new(&self.curl);
        // The first one has to be that: it ignores the user's own settings, which can change everything.
        curl.args(["--disable", "--silent", "--show-error", "--fail"])
            .args(["--globoff", "--proto", &protocol])
            // Otherwise, it only notices after a while that nobody reads any more.
            .arg("--no-buffer")
            .args(["--connect-timeout", "10"])
            .args(["--max-time", &max_time.as_secs().to_string()])
            // A connection over which nothing comes for this long is dead.
            .args(["--speed-limit", "1", "--speed-time", "30"])
            .args(["--url", url]);
        let cannot = || format!("cannot download {url}");
        match run(curl, target, limit, progress).with_context(cannot)? {
            None => Ok(()),
            Some(error) if error.ends_with("error: 404") => Err(Missing(url.to_owned()).into()),
            Some(error) => bail!("{}: {error}", cannot()),
        }
    }

    /// Unpacks a file that zstd has compressed, to at most `limit` bytes.
    pub fn unpack(
        &self,
        source: &Path,
        target: &Path,
        limit: u64,
        stopped: &dyn Fn() -> bool,
    ) -> Result<()> {
        let mut zstd = Command::new(&self.zstd);
        zstd.args(["-q", "-d", "-c", "--"]).arg(source);
        let progress = Progress {
            done: &|_| {},
            stopped,
        };
        let cannot = || format!("cannot unpack {}", source.display());
        if let Some(error) =
            run(zstd, &mut create(target)?, limit, progress).with_context(cannot)?
        {
            bail!("{}: {error}", cannot());
        }
        Ok(())
    }
}

/// Ends the program if this goes out of scope early.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Copies what a program prints to `target`. The result is what it says if it fails.
///
/// The program never gets the file itself. If hotdesk is killed, the program ends as well, because nobody reads what it
/// prints. Otherwise, nothing would limit it any more.
fn run(
    mut command: Command,
    target: &mut dyn Write,
    limit: u64,
    progress: Progress,
) -> Result<Option<String>> {
    let name = command.get_program().display().to_string();
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        // Signals of the terminal should not reach it, because hotdesk decides what they mean.
        .process_group(0)
        .spawn()
        .with_context(|| format!("cannot run {name}"))?;
    let mut running = Running(child);
    let mut output = running.0.stdout.take().context("there is no output")?;
    let interval = INTERVAL.try_into()?;
    let mut buffer = vec![0; 1 << 16];
    let mut length = 0;
    loop {
        ensure!(!(progress.stopped)(), "interrupted");
        match poll(&mut [PollFd::new(&output, PollFlags::IN)], Some(&interval)) {
            Ok(0) | Err(Errno::INTR) => continue,
            result => result?,
        };
        let count = output.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        length += count as u64;
        if length > limit {
            return Err(TooLong(limit).into());
        }
        target.write_all(buffer.get(..count).unwrap_or_default())?;
        (progress.done)(length);
    }
    let status = loop {
        if let Some(status) = running.0.try_wait()? {
            break status;
        }
        ensure!(!(progress.stopped)(), "interrupted");
        sleep(Duration::from_millis(1));
    };
    if status.success() {
        return Ok(None);
    }
    let mut text = Vec::new();
    if let Some(errors) = running.0.stderr.take() {
        errors.take(1000).read_to_end(&mut text)?;
    }
    let text = String::from_utf8_lossy(&text);
    // It looks like "curl: (6) Could not resolve host: example.com".
    let line = text.lines().next().unwrap_or_default();
    let message = line.split_once(") ").map_or(line, |(_, message)| message);
    Ok(Some(match message.trim() {
        "" => format!("{name} has failed ({status})"),
        message => message.to_owned(),
    }))
}

fn create(target: &Path) -> Result<File> {
    File::create(target).with_context(|| format!("cannot create {}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_web() {
        let programs = Programs {
            curl: "/missing/curl".into(),
            zstd: "/missing/zstd".into(),
        };
        for url in ["file:///etc/passwd", "--help", ""] {
            let error = programs.text(url, &|| false).unwrap_err();
            assert!(error.to_string().contains("not an address"), "{error}");
        }
    }
}

/// Runs `sh` and `echo` in the place of the real programs.
#[cfg(test)]
mod integration {
    use super::*;
    use std::{cell::Cell, time::Instant};

    const PROGRESS: Progress = Progress {
        done: &|_| {},
        stopped: &|| false,
    };

    fn sh(script: &str, limit: u64, progress: Progress) -> Result<(Option<String>, String)> {
        let mut target = Vec::new();
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        let error = run(command, &mut target, limit, progress)?;
        Ok((error, String::from_utf8(target)?))
    }

    #[test]
    fn output_and_errors_are_kept_apart() {
        let found = sh("echo out; echo note >&2", 4, PROGRESS).unwrap();
        assert_eq!(found, (None, "out\n".to_owned()));
        let (error, _) = sh("echo 'curl: (6) no such host' >&2; exit 6", 4, PROGRESS).unwrap();
        assert_eq!(error.unwrap(), "no such host");
        let (error, _) = sh("exit 3", 4, PROGRESS).unwrap();
        assert!(error.unwrap().contains("exit status: 3"));
    }

    #[test]
    fn nobody_can_fill_the_disk() {
        let error = sh("echo 1234", 4, PROGRESS).unwrap_err();
        assert!(error.to_string().contains("larger than expected"));
        // Goes on until somebody ends it
        sh("while echo 1234; do :; done", 1000, PROGRESS).unwrap_err();
    }

    #[test]
    fn a_signal_ends_it() {
        let calls = Cell::new(0);
        let progress = Progress {
            done: &|_| {},
            stopped: &|| calls.replace(calls.get() + 1) > 1,
        };
        let start = Instant::now();
        let error = sh("sleep 60", 4, progress).unwrap_err();
        assert_eq!(error.to_string(), "interrupted");
        // It did not just wait for the end.
        assert!(start.elapsed() < Duration::from_secs(50));
    }

    #[test]
    fn a_program_that_closes_its_output_is_not_forgotten() {
        let calls = Cell::new(0);
        let progress = Progress {
            done: &|_| {},
            stopped: &|| calls.replace(calls.get() + 1) > 5,
        };
        let error = sh("exec >&-; sleep 60", 4, progress).unwrap_err();
        assert_eq!(error.to_string(), "interrupted");
    }

    /// `echo` stands in for curl, so the file is what it was asked to do.
    #[test]
    fn neither_settings_nor_servers_change_what_is_fetched() {
        let programs = Programs {
            curl: "echo".into(),
            zstd: "/missing/zstd".into(),
        };
        for protocol in ["http", "https"] {
            let url = format!("{protocol}://site/file");
            let asked = programs.text(&url, &|| false).unwrap();
            let asked = String::from_utf8(asked).unwrap();
            // curl only ignores the user's settings if this comes first.
            assert!(asked.starts_with("--disable "), "{asked}");
            assert!(asked.contains(&format!(" --proto ={protocol} ")), "{asked}");
            assert!(asked.contains(" --fail "), "{asked}");
            assert!(!asked.contains("location"), "{asked}");
            assert!(asked.ends_with(&format!(" --url {url}\n")), "{asked}");
        }
    }
}
