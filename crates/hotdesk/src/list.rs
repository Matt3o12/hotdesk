//! The command that shows the running sessions.

use std::{
    io::{Write, stdout},
    iter::{self, repeat},
    net::Ipv4Addr,
    ops::Range,
    path::Path,
    thread,
    time::Duration,
};

use anyhow::Result;
use hotdesk_control::{Failure, Port};
use hotdesk_folders::real;
use hotdesk_notice::{memory_size, notice, printable};
use hotdesk_running::Session;
use hotdesk_session::{Contact, Running, ports, url, usage};
use hotdesk_usage::Usage;
use humantime::format_rfc3339_seconds;
use serde::Serialize;

const MIB: u64 = 1 << 20;

/// `json` is for scripts, without messages except for errors.
pub fn command(json: bool, cache: &Path, home: &Path) -> Result<()> {
    let Running { sessions, errors } = hotdesk_session::running(cache);
    for error in errors {
        notice(format!("{error:#}"));
    }
    if json {
        writeln!(stdout(), "{}", in_json(&look_at(&sessions))?)?;
        return Ok(());
    }
    if sessions.is_empty() {
        notice("there are no running sessions");
        return Ok(());
    }
    let entries = look_at(&sessions);
    // The paths of projects contain no links.
    let rows = rows(&entries, &real(home));
    stdout().write_all(table(&rows, NUMBERS).as_bytes())?;
    if let [_, _, ..] = &entries[..] {
        notice(total(&entries));
    }
    Ok(())
}

/// What is shown of a session
struct Entry<'a> {
    session: &'a Session,
    /// For how long it runs
    age: Duration,
    usage: Usage,
    /// Missing if the session does not say which ones it has
    ports: Option<Vec<Port>>,
}

/// Measuring and asking the sessions both take a moment, so they happen at the same time.
fn look_at(sessions: &[Contact]) -> Vec<Entry<'_>> {
    let (usage, ports) = thread::scope(|scope| {
        let ports = scope.spawn(|| ports(sessions));
        (usage(sessions), ports.join())
    });
    let ports = ports.unwrap_or_default().into_iter();
    let ports = ports.map(|ports| match ports {
        Ok(ports) => Some(ports),
        Err(Failure::Silent | Failure::OtherVersion) => None,
        // It has none yet, or no longer. An older hotdesk never has any.
        Err(Failure::Missing | Failure::Ended) => Some(Vec::new()),
    });
    let sessions = sessions.iter().zip(usage);
    // If nobody could ask, this is nothing for all of them.
    let entries = sessions.zip(ports.chain(repeat(None)));
    entries
        .map(|((Contact { session, .. }, usage), ports)| Entry {
            session,
            age: session.age(),
            usage,
            ports,
        })
        .collect()
}

const TITLES: [&str; 8] = [
    "NAME", "PROJECT", "RUNS", "CPU", "MEMORY", "UPTIME", "PORTS", "BROWSER",
];

/// The columns for CPU and memory
const NUMBERS: Range<usize> = 3..5;

fn rows(entries: &[Entry], home: &Path) -> Vec<[String; TITLES.len()]> {
    let titles = iter::once(TITLES.map(ToOwned::to_owned));
    titles
        .chain(entries.iter().flat_map(|entry| lines(entry, home)))
        .collect()
}

/// Each port has a line of its own, and the first one also says everything else.
fn lines(entry: &Entry, home: &Path) -> Vec<[String; TITLES.len()]> {
    let Entry {
        session,
        age,
        usage,
        ports,
    } = entry;
    let mut places = match ports.as_deref() {
        None => vec![["?".to_owned(), "?".to_owned()]],
        Some([]) => vec![["-".to_owned(), "-".to_owned()]],
        Some(ports) => {
            let place = |port: &Port| [in_command(*port), url(&session.name, port.host)];
            ports.iter().map(place).collect()
        }
    }
    .into_iter();
    let [port, browser] = places.next().unwrap_or_default();
    let first = [
        printable(&session.name),
        printable(&short(&session.project, home)),
        printable(&session.runs),
        or_unknown(usage.cpu, percent),
        format!(
            "{} / {}",
            or_unknown(usage.memory, memory_size),
            or_unknown(limit(session), memory_size)
        ),
        duration(*age),
        port,
        browser,
    ];
    let others = places.map(|[port, browser]| {
        let mut line = [const { String::new() }; TITLES.len()];
        let [.., last_but_one, last] = &mut line;
        (*last_but_one, *last) = (port, browser);
        line
    });
    iter::once(first).chain(others).collect()
}

/// What all of them use together. If this is not known of one of them, a number would be wrong.
fn total(entries: &[Entry]) -> String {
    let cpu = entries.iter().map(|entry| entry.usage.cpu).sum();
    let memory = entries.iter().map(|entry| entry.usage.memory).sum();
    format!(
        "{} sessions use {} CPU and {} of memory",
        entries.len(),
        or_unknown(cpu, percent),
        or_unknown(memory, memory_size)
    )
}

fn or_unknown<T>(value: Option<T>, show: impl Fn(T) -> String) -> String {
    value.map_or_else(|| "?".to_owned(), show)
}

/// The most memory that its VM can use, in bytes
fn limit(session: &Session) -> Option<u64> {
    session.memory_mib?.checked_mul(MIB)
}

fn percent(value: f64) -> String {
    format!("{value:.0}%")
}

/// A session in JSON. The names are an interface: programs of others rely on them, and specs/cli/sessions.md explains them.
#[derive(Serialize)]
struct ForScripts<'a> {
    name: &'a str,
    project: &'a str,
    runs: &'a str,
    started: Option<String>,
    cpu_percent: Option<f64>,
    memory_bytes: Option<u64>,
    memory_limit_bytes: Option<u64>,
    ports: Option<Vec<PortForScripts>>,
}

/// The same for a port
#[derive(Serialize)]
struct PortForScripts {
    vm_port: u16,
    host_port: u16,
    host_address: Ipv4Addr,
    url: String,
}

fn in_json(entries: &[Entry]) -> Result<String> {
    let entries: Vec<_> = entries
        .iter()
        .map(|entry| {
            let session = entry.session;
            let started = session.started();
            let port = |port: &Port| PortForScripts {
                vm_port: port.vm,
                host_port: port.host,
                // Without one, only this computer can reach it.
                host_address: port.address.unwrap_or(Ipv4Addr::LOCALHOST),
                url: url(&session.name, port.host),
            };
            let ports = entry.ports.as_ref();
            ForScripts {
                name: &session.name,
                project: &session.project,
                runs: &session.runs,
                started: started.map(|time| format_rfc3339_seconds(time).to_string()),
                // More digits would only be noise.
                cpu_percent: entry.usage.cpu.map(|cpu| (cpu * 10.0).round() / 10.0),
                memory_bytes: entry.usage.memory,
                memory_limit_bytes: limit(session),
                ports: ports.map(|ports| ports.iter().map(port).collect()),
            }
        })
        .collect();
    Ok(serde_json::to_string_pretty(&entries)?)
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

/// What is in the columns of `right` ends at the same place, so that numbers are easy to compare.
pub fn table<const COLUMNS: usize>(rows: &[[String; COLUMNS]], right: Range<usize>) -> String {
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
                if right.contains(&column) {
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

    fn session(name: &str, project: &str, memory: Option<u64>) -> Session {
        let text = format!(
            r#"{{"name":"{name}","project":"{project}","runs":"claude","since":0,"memory_mib":{}}}"#,
            memory.map_or("null".to_owned(), |memory| memory.to_string())
        );
        Session::read(text.as_bytes()).unwrap()
    }

    fn port(vm: u16, host: u16) -> Port {
        Port {
            vm,
            host,
            address: None,
        }
    }

    fn usage(cpu: f64, memory: u64) -> Usage {
        Usage {
            cpu: Some(cpu),
            memory: Some(memory),
        }
    }

    #[test]
    fn each_port_has_a_line_and_numbers_end_at_the_same_place() {
        let open = Port {
            address: Some(Ipv4Addr::UNSPECIFIED),
            ..port(80, 8080)
        };
        let sessions = [
            session("review", "/home/me/größer", Some(8192)),
            session("fix-login", "/work", Some(1536)),
            session("old", "/work", None),
        ];
        let [review, fix_login, old] = &sessions;
        let entries = [
            Entry {
                session: review,
                age: Duration::from_hours(2),
                usage: usage(22.4, 1_503_238_554),
                ports: Some(vec![port(3000, 3000), port(5432, 5433), open]),
            },
            Entry {
                session: fix_login,
                age: Duration::from_mins(40),
                usage: usage(310.0, 400 * MIB),
                ports: Some(Vec::new()),
            },
            Entry {
                session: old,
                age: Duration::from_secs(1),
                usage: Usage::default(),
                ports: None,
            },
        ];
        let expected = "\
NAME       PROJECT   RUNS     CPU         MEMORY  UPTIME      PORTS            BROWSER
review     ~/größer  claude   22%    1.4GB / 8GB  2 hours     3000             http://review.localhost:3000
                                                              5433:5432        http://review.localhost:5433
                                                              0.0.0.0:8080:80  http://review.localhost:8080
fix-login  /work     claude  310%  400MB / 1.5GB  40 minutes  -                -
old        /work     claude     ?          ? / ?  1 second    ?                ?
";
        let shown = table(&rows(&entries, Path::new("/home/me")), NUMBERS);
        assert_eq!(shown, expected, "\n{shown}");
    }

    #[test]
    fn the_total_is_only_a_number_if_all_are_known() {
        let session = session("a", "/a", None);
        let entry = |usage| Entry {
            session: &session,
            age: Duration::ZERO,
            usage,
            ports: None,
        };
        let mut entries = vec![
            entry(usage(22.4, (14 << 30) / 10)),
            entry(usage(310.4, 12 << 30)),
        ];
        assert_eq!(
            total(&entries),
            "2 sessions use 333% CPU and 13.3GB of memory"
        );
        entries.push(entry(Usage::default()));
        assert_eq!(total(&entries), "3 sessions use ? CPU and ? of memory");
    }

    #[test]
    fn scripts_get_the_same_in_json() {
        let sessions = [
            session("review", "/home/me/größer", Some(8192)),
            session("old", "/work", None),
        ];
        let open = Port {
            address: Some(Ipv4Addr::UNSPECIFIED),
            ..port(80, 8080)
        };
        let [review, old] = &sessions;
        let entries = [
            Entry {
                session: review,
                age: Duration::ZERO,
                usage: usage(22.44, 1_503_238_554),
                ports: Some(vec![port(3000, 3000), open]),
            },
            Entry {
                session: old,
                age: Duration::ZERO,
                usage: Usage::default(),
                ports: None,
            },
        ];
        let expected = r#"[
  {
    "name": "review",
    "project": "/home/me/größer",
    "runs": "claude",
    "started": "1970-01-01T00:00:00Z",
    "cpu_percent": 22.4,
    "memory_bytes": 1503238554,
    "memory_limit_bytes": 8589934592,
    "ports": [
      {
        "vm_port": 3000,
        "host_port": 3000,
        "host_address": "127.0.0.1",
        "url": "http://review.localhost:3000"
      },
      {
        "vm_port": 80,
        "host_port": 8080,
        "host_address": "0.0.0.0",
        "url": "http://review.localhost:8080"
      }
    ]
  },
  {
    "name": "old",
    "project": "/work",
    "runs": "claude",
    "started": "1970-01-01T00:00:00Z",
    "cpu_percent": null,
    "memory_bytes": null,
    "memory_limit_bytes": null,
    "ports": null
  }
]"#;
        assert_eq!(in_json(&entries).unwrap(), expected);
        assert_eq!(in_json(&[]).unwrap(), "[]");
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
        assert_eq!(table(&rows, 0..0), "A       B\ngrößer  b\n");
        assert_eq!(table(&rows, 0..1), "     A  B\ngrößer  b\n");
    }
}
