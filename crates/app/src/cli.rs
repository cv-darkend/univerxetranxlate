//! Command-line arguments.

use std::{ffi::OsString, fmt};

pub const HELP: &str = "\
univerxetranxlate: translate the selected text in a popup

Usage: univerxetranxlate [OPTIONS]

Options:
      --demo  Open the popup with fixed sample texts (no network, no hotkey)
  -h, --help  Print this help

This is an early spike: the Ctrl+Q hotkey and translation do not work yet.
";

/// What the command line asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Run,
    Demo,
    Help,
}

/// An argument that the program does not know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownArgument(String);

impl fmt::Display for UnknownArgument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown argument '{}'", self.0)
    }
}

/// Parses the arguments that follow the program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, UnknownArgument> {
    let mut command = Command::Run;
    for arg in args {
        match arg.to_str() {
            Some("--help" | "-h") => return Ok(Command::Help),
            Some("--demo") => command = Command::Demo,
            _ => return Err(UnknownArgument(arg.to_string_lossy().into_owned())),
        }
    }
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Command, UnknownArgument> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn no_arguments_run_the_translator() {
        assert_eq!(parse_strs(&[]), Ok(Command::Run));
    }

    #[test]
    fn known_flags_select_their_command() {
        assert_eq!(parse_strs(&["--demo"]), Ok(Command::Demo));
        assert_eq!(parse_strs(&["--help"]), Ok(Command::Help));
        assert_eq!(parse_strs(&["-h"]), Ok(Command::Help));
        assert_eq!(parse_strs(&["--demo", "--help"]), Ok(Command::Help));
    }

    #[test]
    fn unknown_arguments_are_rejected_by_name() {
        for (args, unknown) in [
            (&["--nope"][..], "--nope"),
            (&["--demo", "extra"][..], "extra"),
            (&["demo"][..], "demo"),
            (&[""][..], ""),
        ] {
            assert_eq!(
                parse_strs(args),
                Err(UnknownArgument(unknown.to_owned())),
                "{args:?}"
            );
        }
    }
}
