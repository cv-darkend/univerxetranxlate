//! The command line as a user sees it: exit code, stdout and stderr.

use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_univerxetranxlate"))
        .args(args)
        .output()
        .expect("the binary runs")
}

fn stdout(output: &Output) -> &str {
    std::str::from_utf8(&output.stdout).expect("stdout is UTF-8")
}

fn stderr(output: &Output) -> &str {
    std::str::from_utf8(&output.stderr).expect("stderr is UTF-8")
}

#[test]
fn help_goes_to_stdout_and_succeeds() {
    for flag in ["--help", "-h"] {
        let output = run(&[flag]);
        assert_eq!(output.status.code(), Some(0), "{flag}");
        assert_eq!(
            stdout(&output),
            "\
univerxetranxlate: translate the selected text in a popup

Usage: univerxetranxlate [OPTIONS]

Options:
      --demo  Open the popup with fixed sample texts (no network, no hotkey)
  -h, --help  Print this help

This is an early spike: the Ctrl+Q hotkey and translation do not work yet.
"
        );
        assert_eq!(stderr(&output), "");
    }
}

#[test]
fn an_unknown_argument_fails_with_a_clear_error() {
    let output = run(&["--nope"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert_eq!(
        stderr(&output),
        "error: unknown argument '--nope'\nRun 'univerxetranxlate --help' for the options.\n"
    );
}

#[test]
fn running_without_arguments_says_the_hotkey_is_missing() {
    let output = run(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    let platform_note = if cfg!(windows) {
        String::new()
    } else {
        format!(
            "note: {} is not supported yet; only Windows is\n",
            std::env::consts::OS
        )
    };
    assert_eq!(
        stderr(&output),
        format!(
            "error: the Ctrl+Q hotkey and translation are not implemented yet\n\
             {platform_note}\
             Run 'univerxetranxlate --demo' to see the popup.\n"
        )
    );
}

/// GPUI would otherwise keep running with an invisible window.
#[cfg(target_os = "linux")]
#[test]
fn the_demo_without_a_display_fails_instead_of_hiding() {
    let output = Command::new("env")
        .args(["-u", "DISPLAY", "-u", "WAYLAND_DISPLAY", "timeout", "20"])
        .args([env!("CARGO_BIN_EXE_univerxetranxlate"), "--demo"])
        .output()
        .expect("the binary runs");
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    assert_eq!(
        stderr(&output),
        "error: the demo popup could not open: no display found (on Linux it needs Wayland)\n"
    );
}
