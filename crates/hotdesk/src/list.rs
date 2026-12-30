//! The command that shows the running sessions.

use std::{
    io::{Write, stdout},
    path::Path,
    time::Duration,
};

use anyhow::Result;
use hotdesk_control::{Failure, Port};
use hotdesk_folders::real;
use hotdesk_notice::{notice, printable};
use hotdesk_session::{Contact, Running, ports, url};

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
    let mut rows =
        vec![["NAME", "PROJECT", "RUNS", "SINCE", "PORTS", "BROWSER"].map(ToOwned::to_owned)];
    let ports = ports(&sessions).into_iter().map(|ports| match ports {
        Ok(ports) => Some(ports),
        Err(Failure::Silent | Failure::OtherVersion) => None,
        // It has none yet, or no longer. An older hotdesk never has any.
        Err(Failure::Missing | Failure::Ended) => Some(Vec::new()),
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
                    show(ports.as_deref(), in_command),
                    show(ports.as_deref(), |port| url(&session.name, port.host)),
                ]
            }),
    );
    stdout().write_all(table(&rows, 0).as_bytes())?;
    Ok(())
}

/// Something for each of these ports. If the session does not say which ones it has, there is a question mark.
fn show(ports: Option<&[Port]>, show: impl Fn(Port) -> String) -> String {
    let Some(ports) = ports else {
        return "?".to_owned();
    };
    let shown: Vec<_> = ports.iter().copied().map(show).collect();
    if shown.is_empty() {
        return "-".to_owned();
    }
    shown.join(", ")
}

/// In the form that 'hotdesk forward' understands
fn in_command(Port { vm, host, address }: Port) -> String {
    match address {
        // Others can reach it.
        Some(address) => format!("{address}:{host}:{vm}"),
        None if vm == host => vm.to_string(),
        None => format!("{host}:{vm}"),
    }
}

/// The path as a person would write it.
fn short(path: &str, home: &Path) -> String {
    match Path::new(path).strip_prefix(home) {
        Ok(rest) => Path::new("~").join(rest).display().to_string(),
        Err(_) => path.to_owned(),
    }
}

/// The first columns, as many as `right`, end at the same place, so that numbers are easy to compare.
pub fn table<const COLUMNS: usize>(rows: &[[String; COLUMNS]], right: usize) -> String {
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
            .enumerate()
            .map(|(column, (cell, width))| {
                if column < right {
                    format!("{cell:>width$}")
                } else {
                    format!("{cell:width$}")
                }
            })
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
    use std::net::Ipv4Addr;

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
        let port = |vm, host| Port {
            vm,
            host,
            address: None,
        };
        let ports = [port(80, 8080), port(3000, 3001)];
        let same = [port(3000, 3000)];
        let shown = |ports| show(ports, in_command);
        assert_eq!(shown(Some(&same)), "3000");
        assert_eq!(shown(None), "?");
        assert_eq!(shown(Some(&[])), "-");
        assert_eq!(shown(Some(&ports)), "8080:80, 3001:3000");
        let open = Port {
            address: Some(Ipv4Addr::UNSPECIFIED),
            ..port(3000, 3000)
        };
        assert_eq!(shown(Some(&[open])), "0.0.0.0:3000:3000");
        let shown = show(Some(&ports), |port| url("a", port.host));
        assert_eq!(shown, "http://a.localhost:8080, http://a.localhost:3001");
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
        assert_eq!(table(&rows, 0), "A       B\ngrößer  b\n");
        assert_eq!(table(&rows, 1), "     A  B\ngrößer  b\n");
    }
}
