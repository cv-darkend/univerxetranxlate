//! Command-line arguments.

use std::{ffi::OsString, fmt};

use univerxetranxlate_core::translate::{InvalidLanguage, Language};

pub const HELP: &str = "\
univerxetranxlate: translate the selected text in a popup

Usage: univerxetranxlate [OPTIONS]

Without --demo it keeps running: select text in any application and press
Ctrl+Q. To quit, press Ctrl+C in its console or close the console.
It works on Windows, and on Linux in a Wayland session. There the desktop asks
once whether you accept the hotkey, and you can choose other keys.

Options:
      --to <CODE>  Language to translate into, such as en or zh-CN [default: es]
      --demo       Open the popup with fixed sample texts (no network, no hotkey)
  -h, --help       Print this help

The selected text is sent to MyMemory (https://mymemory.translated.net).
";

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    Run { to: Language },
    Demo,
    Help,
}

/// A command line that the program does not understand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArgumentError {
    Unknown(String),
    MissingLanguage,
    InvalidLanguage(String),
    LanguageInDemo,
}

impl fmt::Display for ArgumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(argument) => write!(f, "unknown argument '{argument}'"),
            Self::MissingLanguage => {
                f.write_str("--to needs a language code, such as \"es\" or \"zh-CN\"")
            }
            Self::InvalidLanguage(code) => write!(f, "--to: '{code}' is {InvalidLanguage}"),
            Self::LanguageInDemo => {
                f.write_str("--to cannot be used with --demo, whose texts are fixed")
            }
        }
    }
}

/// Parses the arguments that follow the program name.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, ArgumentError> {
    let mut args = args.into_iter();
    let mut demo = false;
    let mut to = None;
    while let Some(arg) = args.next() {
        let arg = arg.to_string_lossy();
        match &*arg {
            "--help" | "-h" => return Ok(Command::Help),
            "--demo" => demo = true,
            "--to" => {
                let code = args
                    .next()
                    .map(|code| code.to_string_lossy().into_owned())
                    .filter(|code| !code.starts_with('-'))
                    .ok_or(ArgumentError::MissingLanguage)?;
                to = Some(parse_language(&code)?);
            }
            _ => match arg.strip_prefix("--to=") {
                Some(code) => to = Some(parse_language(code)?),
                None => return Err(ArgumentError::Unknown(arg.into_owned())),
            },
        }
    }
    match (demo, to) {
        (true, Some(_)) => Err(ArgumentError::LanguageInDemo),
        (true, None) => Ok(Command::Demo),
        (false, to) => Ok(Command::Run {
            to: to.unwrap_or_default(),
        }),
    }
}

fn parse_language(code: &str) -> Result<Language, ArgumentError> {
    code.parse()
        .map_err(|InvalidLanguage| ArgumentError::InvalidLanguage(code.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Command, ArgumentError> {
        parse(args.iter().map(OsString::from))
    }

    fn run_to(code: &str) -> Result<Command, ArgumentError> {
        let to = code.parse().expect("a valid code");
        Ok(Command::Run { to })
    }

    #[test]
    fn no_arguments_translate_into_spanish() {
        assert_eq!(parse_strs(&[]), run_to("es"));
    }

    #[test]
    fn the_target_language_can_be_chosen() {
        assert_eq!(parse_strs(&["--to", "en"]), run_to("en"));
        assert_eq!(parse_strs(&["--to=zh-CN"]), run_to("zh-CN"));
        assert_eq!(parse_strs(&["--to", "en", "--to", "fr"]), run_to("fr"));
    }

    #[test]
    fn a_target_language_must_follow_and_be_a_code() {
        assert_eq!(parse_strs(&["--to"]), Err(ArgumentError::MissingLanguage));
        assert_eq!(
            parse_strs(&["--to", "--help"]),
            Err(ArgumentError::MissingLanguage)
        );
        for code in ["", "spanish", "e", "es_ES"] {
            assert_eq!(
                parse_strs(&["--to", code]),
                Err(ArgumentError::InvalidLanguage(code.to_owned()))
            );
        }
    }

    #[test]
    fn the_demo_takes_no_target_language() {
        for args in [&["--demo", "--to", "en"], &["--to", "en", "--demo"]] {
            assert_eq!(parse_strs(args), Err(ArgumentError::LanguageInDemo));
        }
    }

    #[test]
    fn known_flags_select_their_command() {
        assert_eq!(parse_strs(&["--demo"]), Ok(Command::Demo));
        assert_eq!(parse_strs(&["--help"]), Ok(Command::Help));
        assert_eq!(parse_strs(&["-h"]), Ok(Command::Help));
        assert_eq!(parse_strs(&["--demo", "--help"]), Ok(Command::Help));
        assert_eq!(parse_strs(&["--to", "en", "-h"]), Ok(Command::Help));
    }

    #[test]
    fn unknown_arguments_are_rejected_by_name() {
        for (args, unknown) in [
            (&["--nope"][..], "--nope"),
            (&["--demo", "extra"][..], "extra"),
            (&["demo"][..], "demo"),
            (&["--too"][..], "--too"),
            (&[""][..], ""),
        ] {
            assert_eq!(
                parse_strs(args),
                Err(ArgumentError::Unknown(unknown.to_owned())),
                "{args:?}"
            );
        }
    }
}
