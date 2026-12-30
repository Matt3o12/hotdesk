//! What the logs on the host and in VMs have in common: which events somebody wants to see, and how each of them becomes a
//! line of text. It also prints them to the terminal.
//!
//! An event can contain text that an agent has chosen, such as the name of a file. In a line, it can neither control a
//! terminal nor look like another line.

use std::{
    env::{self, VarError},
    fmt::{Debug, Write as _},
    io::{IsTerminal, Write as _, stderr},
};

use hotdesk_notice::printable;
use tracing::{
    Event, Metadata, Subscriber,
    field::{Field, Visit},
    metadata::LevelFilter,
};
use tracing_subscriber::{
    EnvFilter, Layer,
    layer::{Context, Filter},
    registry::LookupSpan,
};

/// What the terminal shows
const TERMINAL: &str = "HOTDESK_STDERR_LOG";

/// Longer lines are hard to read.
pub const MAX_LENGTH: usize = 16 << 10;

/// Which events the user wants, as the variable says it. `default` counts if it is missing or empty.
pub fn filter(variable: &str, default: &str) -> Result<EnvFilter, String> {
    let wanted = match env::var(variable) {
        Ok(wanted) if !wanted.trim().is_empty() => wanted,
        Ok(_) | Err(VarError::NotPresent) => default.to_owned(),
        Err(VarError::NotUnicode(_)) => return Err(format!("{variable} is no valid text")),
    };
    parse(&wanted).map_err(|reason| format!("cannot use {variable}: {}", printable(&reason)))
}

fn parse(wanted: &str) -> Result<EnvFilter, String> {
    let parts: Vec<_> = wanted.split(',').map(str::trim).collect();
    for part in &parts {
        // A filter for a span can contain the character as well, but only in brackets.
        let has_level = part.rsplit(']').next().unwrap_or_default().contains('=');
        // The library takes a single word for a component, so nobody would notice a typo.
        if !part.is_empty() && !has_level && part.parse::<LevelFilter>().is_err() {
            return Err(format!(
                "'{part}' is no level. Possible are off, error, warn, info, debug and trace. For a single component, \
                 write COMPONENT=LEVEL"
            ));
        }
    }
    EnvFilter::try_new(parts.join(","))
        .map_err(|error| format!("'{wanted}' is not possible: {error}"))
}

/// Passes on each event as a line of text, without its end. What gets it decides about the rest.
pub struct Lines<F>(pub F);

impl<S: Subscriber, F: Fn(&Metadata, &str) + 'static> Layer<S> for Lines<F> {
    fn on_event(&self, event: &Event, _: Context<S>) {
        let mut text = Text::default();
        event.record(&mut text);
        (self.0)(event.metadata(), &text.line());
    }
}

/// Prints the events that the user wants to see in the terminal.
pub fn terminal<S: Subscriber + for<'a> LookupSpan<'a>>() -> Result<impl Layer<S>, String> {
    Ok(terminal_with(filter(TERMINAL, "error")?))
}

/// The same without what the user wants, for a program that has to go on although that is not usable.
pub fn terminal_by_default<S: Subscriber + for<'a> LookupSpan<'a>>() -> impl Layer<S> {
    terminal_with(LevelFilter::ERROR)
}

fn terminal_with<S: Subscriber + for<'a> LookupSpan<'a>>(
    filter: impl Filter<S> + 'static,
) -> impl Layer<S> {
    Lines(print).with_filter(filter)
}

fn print(metadata: &Metadata, line: &str) {
    // While a program in the VM has the terminal, that does not go back to the start of the line by itself.
    let end = if stderr().is_terminal() { "\r\n" } else { "\n" };
    let level = metadata.level().as_str().to_lowercase();
    let line = format!("hotdesk: {level}: {}: {line}{end}", metadata.target());
    let _ = stderr().write_all(line.as_bytes());
}

#[derive(Default)]
struct Text {
    message: String,
    /// Everything else, with names
    values: String,
}

impl Text {
    fn line(&self) -> String {
        let line = printable(&format!("{}{}", self.message, self.values));
        if line.len() <= MAX_LENGTH {
            return line;
        }
        let end = line.floor_char_boundary(MAX_LENGTH);
        let (start, rest) = line.split_at(end);
        format!("{start} [{} more bytes are left out]", rest.len())
    }
}

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
        // This cannot fail.
        let _ = if field.name() == "message" {
            write!(self.message, "{value:?}")
        } else {
            write!(self.values, " {}={value:?}", field.name())
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tracing::{debug, info, subscriber::with_default, warn};
    use tracing_subscriber::{layer::SubscriberExt, registry};

    /// What is logged with this filter
    fn logged(filter: &str, log: impl FnOnce()) -> Vec<String> {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let theirs = Arc::clone(&lines);
        let layer = Lines(move |metadata: &Metadata, line: &str| {
            let line = format!("{} {line}", metadata.level());
            theirs.lock().unwrap().push(line);
        });
        let layer = layer.with_filter(parse(filter).unwrap());
        with_default(registry().with(layer), log);
        lines.lock().unwrap().clone()
    }

    #[test]
    fn typos_are_refused() {
        for good in [
            "off",
            "INFO",
            "debug",
            "info,hotdesk_proxy=trace",
            "hotdesk_proxy=off",
            " info , a=debug ,",
            "a[span{field=1}]=debug",
        ] {
            assert!(parse(good).is_ok(), "{good}");
        }
        for wrong in [
            "debgu",
            "info,debgu",
            "hotdesk_proxy",
            "info,hotdesk_proxy",
            "a[span{field=1}]",
            "a=debgu",
        ] {
            let error = parse(wrong).err().unwrap();
            assert!(error.contains(wrong.trim_start_matches("info,")), "{error}");
        }
        assert!(
            parse("debgu")
                .err()
                .unwrap()
                .contains("'debgu' is no level")
        );
    }

    #[test]
    fn the_filter_chooses_levels_and_components() {
        let log = || {
            debug!("one");
            info!("two");
            info!(target: "other", "three");
            warn!(target: "other", "four");
        };
        assert_eq!(logged("info", log), ["INFO two", "INFO three", "WARN four"]);
        assert_eq!(
            logged("debug,other=warn", log),
            ["DEBUG one", "INFO two", "WARN four"]
        );
        assert_eq!(logged("off", log), [""; 0]);
    }

    #[test]
    fn an_event_is_one_harmless_line() {
        let name = "a\x1b[2J\nb\u{202e}";
        let lines = logged("info", || info!(count = 2, name, "opening {name}"));
        assert_eq!(
            lines,
            [concat!(
                r"INFO opening a\u{1b}[2J\nb\u{202e} count=2 ",
                r#"name="a\u{1b}[2J\nb\u{202e}""#
            )]
        );
    }

    #[test]
    fn long_lines_are_cut_off() {
        let long = "ä".repeat(MAX_LENGTH);
        let lines = logged("info", || info!("x{long}"));
        let line = lines[0].strip_prefix("INFO ").unwrap();
        assert!(line.len() < MAX_LENGTH + 100);
        assert!(line.ends_with("ä [16386 more bytes are left out]"));
    }
}
