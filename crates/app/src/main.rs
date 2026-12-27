//! univerxetranxlate: translate the selected text in a popup.

mod app;
mod cli;
mod direction;
mod popup;
#[cfg_attr(target_os = "linux", path = "screen_linux.rs")]
mod screen;
mod session;
#[cfg(windows)]
mod watch;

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
        Ok(cli::Command::Run { to }) => match app::run(to) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                report_failure(&error);
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("error: {error}");
            eprintln!("Run 'univerxetranxlate --help' for the options.");
            ExitCode::from(2)
        }
    }
}

/// Says why the program cannot start, on the console and in a window: started from Explorer, the
/// console closes with the program.
fn report_failure(error: &str) {
    eprintln!("error: {error}");
    univerxetranxlate_platform::show_error("univerxetranxlate could not start", error);
}
