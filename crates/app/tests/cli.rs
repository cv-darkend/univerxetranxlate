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
    for args in [&["--help"][..], &["-h"], &["--to", "en", "--help"]] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(0), "{args:?}");
        assert_eq!(
            stdout(&output),
            "\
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
fn a_wrong_target_language_fails_with_a_clear_error() {
    for (args, error) in [
        (
            &["--to"][..],
            "--to needs a language code, such as \"es\" or \"zh-CN\"",
        ),
        (
            &["--to", "--demo"],
            "--to needs a language code, such as \"es\" or \"zh-CN\"",
        ),
        (
            &["--to", "spanish!"],
            "--to: 'spanish!' is not a language code; use one like \"es\" or \"zh-CN\"",
        ),
        (
            &["--to="],
            "--to: '' is not a language code; use one like \"es\" or \"zh-CN\"",
        ),
        (
            &["--to", "en", "--demo"],
            "--to cannot be used with --demo, whose texts are fixed",
        ),
        (
            &["--demo", "--to=en"],
            "--to cannot be used with --demo, whose texts are fixed",
        ),
    ] {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert_eq!(stdout(&output), "", "{args:?}");
        assert_eq!(
            stderr(&output),
            format!("error: {error}\nRun 'univerxetranxlate --help' for the options.\n"),
            "{args:?}"
        );
    }
}

/// With a desktop it registers the hotkey and keeps running, so this must not find one.
#[cfg(target_os = "linux")]
#[test]
fn without_a_wayland_session_it_says_what_it_needs() {
    for args in [&[][..], &["--to", "en"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_univerxetranxlate"))
            .args(args)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .output()
            .expect("the binary runs");
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        assert_eq!(stdout(&output), "", "{args:?}");
        assert_eq!(
            stderr(&output),
            "error: no Wayland session was found; on Linux the program needs one and does not \
             work with X11\n",
            "{args:?}"
        );
    }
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
