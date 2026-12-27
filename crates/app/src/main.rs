//! univerxetranxlate: translate the selected text in a popup.

mod cli;
mod popup;

use std::process::ExitCode;

fn main() -> ExitCode {
    match cli::parse(std::env::args_os().skip(1)) {
        Ok(cli::Command::Help) => {
            print!("{}", cli::HELP);
            ExitCode::SUCCESS
        }
        Ok(cli::Command::Demo) => match popup::run_demo() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: the demo popup could not open: {error}");
                ExitCode::FAILURE
            }
        },
        Ok(cli::Command::Run) => {
            eprintln!("error: the Ctrl+Q hotkey and translation are not implemented yet");
            if let Err(unsupported) = univerxetranxlate_platform::ensure_supported() {
                eprintln!("note: {unsupported}");
            }
            eprintln!("Run 'univerxetranxlate --demo' to see the popup.");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("error: {error}");
            eprintln!("Run 'univerxetranxlate --help' for the options.");
            ExitCode::from(2)
        }
    }
}
