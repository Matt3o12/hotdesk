use clap::Parser;

/// Start a coding agent in a disposable Linux VM
#[derive(Debug, Parser)]
#[command(version, arg_required_else_help = true)]
struct Cli {}

fn main() {
    Cli::parse();
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, error::ErrorKind};

    fn error_kind(args: &[&str]) -> ErrorKind {
        Cli::try_parse_from(args).unwrap_err().kind()
    }

    #[test]
    fn definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn help_and_version_are_known() {
        assert_eq!(error_kind(&["hotdesk", "--help"]), ErrorKind::DisplayHelp);
        assert_eq!(
            error_kind(&["hotdesk", "--version"]),
            ErrorKind::DisplayVersion
        );
    }

    #[test]
    fn anything_else_is_an_error() {
        assert_eq!(
            error_kind(&["hotdesk", "claude"]),
            ErrorKind::UnknownArgument
        );
    }
}
