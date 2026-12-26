//! The command that shows the running sessions.

use std::{
    io::{Write, stdout},
    path::Path,
    thread::{self, ScopedJoinHandle},
    time::Duration,
};

use anyhow::Result;
use hotdesk_control::{Answer, Failure, Port, Request};
use hotdesk_folders::real;
use hotdesk_notice::{notice, printable};
use hotdesk_session::{Contact, Running};

pub fn command(cache: &Path, home: &Path) -> Result<()> {
    let Running { sessions, errors } = hotdesk_session::running(cache);
    for error in errors {
        notice(format!("{error:#}"));
    }
    if sessions.is_empty() {
        notice("there are no running sessions");
        return Ok(());
    }
    // The paths of projects contain no links.
    let home = real(home);
    let mut rows = vec![["NAME", "PROJECT", "RUNS", "SINCE", "PORTS"].map(ToOwned::to_owned)];
    // One that does not answer takes a while, but only once.
    let ports: Vec<_> = thread::scope(|scope| {
        let ask = |one| scope.spawn(move || ports(one));
        let threads: Vec<_> = sessions.iter().map(ask).collect();
        let ports = threads.into_iter().map(ScopedJoinHandle::join);
        ports
            .map(|ports| ports.unwrap_or_else(|_| UNKNOWN.to_owned()))
            .collect()
    });
    rows.extend(
        sessions
            .iter()
            .zip(ports)
            .map(|(Contact { session, .. }, ports)| {
                [
                    printable(&session.name),
                    printable(&short(&session.project, &home)),
                    printable(&session.runs),
                    duration(session.age()),
                    ports,
                ]
            }),
    );
    stdout().write_all(table(&rows).as_bytes())?;
    Ok(())
}

/// The session does not say it.
const UNKNOWN: &str = "?";

fn ports(contact: &Contact) -> String {
    match contact.ask(Request::Ports).map(|answered| answered.answer) {
        Ok(Answer::Ports(ports)) => show(&ports),
        Ok(_) | Err(Failure::Silent | Failure::OtherVersion) => UNKNOWN.to_owned(),
        // It has none yet, or no longer. An older hotdesk never has any.
        Err(Failure::Missing | Failure::Ended) => show(&[]),
    }
}

/// In the form that 'hotdesk forward' understands
fn show(ports: &[Port]) -> String {
    if ports.is_empty() {
        return "-".to_owned();
    }
    let show = |Port { vm, host }: &Port| {
        if vm == host {
            vm.to_string()
        } else {
            format!("{host}:{vm}")
        }
    };
    ports.iter().map(show).collect::<Vec<_>>().join(", ")
}

/// The path as a person would write it.
fn short(path: &str, home: &Path) -> String {
    match Path::new(path).strip_prefix(home) {
        Ok(rest) => Path::new("~").join(rest).display().to_string(),
        Err(_) => path.to_owned(),
    }
}

fn table<const COLUMNS: usize>(rows: &[[String; COLUMNS]]) -> String {
    let mut widths = [0; COLUMNS];
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = cell.chars().count().max(*width);
        }
    }
    let mut shown = String::new();
    for row in rows {
        let cells = row.iter().zip(widths);
        let cells: Vec<_> = cells
            .map(|(cell, width)| format!("{cell:width$}"))
            .collect();
        shown.push_str(cells.join("  ").trim_end());
        shown.push('\n');
    }
    shown
}

/// In the largest unit that fits
fn duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (number, unit) = match seconds {
        86400.. => (seconds / 86400, "day"),
        3600.. => (seconds / 3600, "hour"),
        60.. => (seconds / 60, "minute"),
        _ => (seconds, "second"),
    };
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {unit}{plural}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_are_short() {
        for (seconds, expected) in [
            (0, "0 seconds"),
            (1, "1 second"),
            (59, "59 seconds"),
            (60, "1 minute"),
            (7199, "1 hour"),
            (7200, "2 hours"),
            (200_000, "2 days"),
        ] {
            assert_eq!(duration(Duration::from_secs(seconds)), expected);
        }
    }

    #[test]
    fn ports_look_like_on_the_command_line() {
        let port = |vm, host| Port { vm, host };
        assert_eq!(show(&[]), "-");
        assert_eq!(show(&[port(3000, 3000)]), "3000");
        assert_eq!(
            show(&[port(80, 8080), port(3000, 3001)]),
            "8080:80, 3001:3000"
        );
    }

    #[test]
    fn the_home_folder_is_short() {
        let home = Path::new("/home/me");
        assert_eq!(short("/home/me/dev/a", home), "~/dev/a");
        assert_eq!(short("/home/me2/a", home), "/home/me2/a");
    }

    #[test]
    fn columns_are_as_wide_as_needed() {
        let rows = [["A", "B"], ["größer", "b"]].map(|row| row.map(ToOwned::to_owned));
        assert_eq!(table(&rows), "A       B\ngrößer  b\n");
    }
}
