//! Usage: `hotdesk-clipboard [--unprotected] [--pasteboard NAME] FOLDER`
//!
//! Writes the copy into the folder. What it reads can come from anywhere, so it runs in a sandbox of macOS. The options
//! are only for tests: a sandbox cannot start in another one, and a pasteboard with a name is not the user's clipboard.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod sandbox;

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use std::{env, fs::File, path::PathBuf};

    use anyhow::Context;
    use hotdesk_clipboard::{CONTENT, Caller, Message, broken_off, copy};

    const USAGE: &str = "usage: hotdesk-clipboard FOLDER (only meant to be run by hotdesk)";
    let mut arguments: Vec<_> = env::args_os().skip(1).collect();
    let folder = PathBuf::from(arguments.pop().context(USAGE)?).canonicalize()?;
    let mut options = arguments.iter();
    let mut is_unprotected = false;
    let mut pasteboard = None;
    while let Some(option) = options.next() {
        match option.to_str() {
            Some(sandbox::INSIDE) => is_unprotected = true,
            Some("--pasteboard") => {
                let name = options.next().and_then(|name| name.to_str());
                pasteboard = Some(name.context(USAGE)?);
            }
            _ => anyhow::bail!(USAGE),
        }
    }
    let clipboard = mac::Pasteboard::new(pasteboard);
    if !is_unprotected {
        // If the sandbox fails, nobody can say anything any more.
        if clipboard.has_something() {
            Hotdesk.say(&Message::Found)?;
        }
        return Err(sandbox::enter(&arguments, &folder));
    }

    let outcome = File::create_new(folder.join(CONTENT))
        .map_err(Into::into)
        .and_then(|mut content| copy(&clipboard, &mut content, &mut Hotdesk));
    // If the caller is gone, this fails as well.
    Hotdesk.say(&Message::Done(
        outcome.unwrap_or_else(|error| broken_off(&error)),
    ))
}

#[cfg(target_os = "macos")]
struct Hotdesk;

#[cfg(target_os = "macos")]
impl hotdesk_clipboard::Caller for Hotdesk {
    /// If nobody listens any more, this fails, and the program ends before the next step.
    fn say(&mut self, message: &hotdesk_clipboard::Message) -> anyhow::Result<()> {
        use std::io::Write;
        let line = serde_json::to_string(message)?;
        Ok(writeln!(std::io::stdout(), "{line}")?)
    }

    fn listen(&mut self) -> anyhow::Result<String> {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        Ok(line.trim_end().to_owned())
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("this only works on macOS");
}
