//! Operating system integration of univerxetranxlate.
//!
//! Windows is the first supported system; every other one gets [`UnsupportedPlatform`].

use std::fmt;

/// The operating system has no integration yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsupportedPlatform {
    os: String,
}

impl fmt::Display for UnsupportedPlatform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} is not supported yet; only Windows is", self.os)
    }
}

impl std::error::Error for UnsupportedPlatform {}

/// Checks that this system can run the hotkey and read the selected text.
pub fn ensure_supported() -> Result<(), UnsupportedPlatform> {
    support_for(std::env::consts::OS)
}

fn support_for(os: &str) -> Result<(), UnsupportedPlatform> {
    match os {
        "windows" => Ok(()),
        _ => Err(UnsupportedPlatform { os: os.to_owned() }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_supported() {
        assert_eq!(support_for("windows"), Ok(()));
    }

    #[test]
    fn other_systems_say_they_are_not_supported_yet() {
        for os in ["linux", "macos"] {
            let error = support_for(os).expect_err(os);
            assert_eq!(
                error.to_string(),
                format!("{os} is not supported yet; only Windows is")
            );
        }
    }

    #[test]
    fn the_running_system_is_the_one_checked() {
        assert_eq!(ensure_supported().is_ok(), cfg!(windows));
    }
}
