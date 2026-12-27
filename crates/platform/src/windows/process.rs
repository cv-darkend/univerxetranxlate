//! Which program a process runs, and whether Windows lets it get our keys.

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TOKEN_MANDATORY_LABEL,
    TOKEN_QUERY, TokenIntegrityLevel,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};

/// The program of a process: its executable file, so that all its processes count as one. If
/// Windows does not tell, the process itself.
pub(super) fn program_of(process: u32) -> String {
    executable_of(process).unwrap_or_else(|| format!("process {process}"))
}

/// Windows drops the keys that we send to a process with a higher integrity level than ours, and
/// does not say so. If a level is unknown, it probably is a higher one.
pub(super) fn gets_our_keys(process: u32) -> bool {
    match (integrity_of(process), integrity_of(std::process::id())) {
        (Some(theirs), Some(ours)) => theirs <= ours,
        _ => false,
    }
}

fn executable_of(process: u32) -> Option<String> {
    let process = open(process)?;
    // The longest path that Windows has.
    let mut path = vec![0; 32_768];
    let mut length = path.len() as u32;
    // SAFETY: the handle is open, and the buffer has the length that the call gets.
    let found = unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            path.as_mut_ptr(),
            &mut length,
        )
    };
    (found != 0).then(|| String::from_utf16_lossy(&path[..length as usize]))
}

/// The integrity level: 0x2000 for normal programs, 0x3000 for those run as administrator.
fn integrity_of(process: u32) -> Option<u32> {
    let process = open(process)?;
    let mut token = Handle(std::ptr::null_mut());
    // SAFETY: the handle is open, and the call fills in the local, which closes it.
    if unsafe { OpenProcessToken(process.0, TOKEN_QUERY, &mut token.0) } == 0 {
        return None;
    }
    // Room for the structure and the identifier that follows it, aligned for both.
    let mut buffer = [0u64; 32];
    let mut length = 0;
    // SAFETY: the token is open, and the buffer has the size that the call gets.
    let found = unsafe {
        GetTokenInformation(
            token.0,
            TokenIntegrityLevel,
            buffer.as_mut_ptr().cast(),
            size_of_val(&buffer) as u32,
            &mut length,
        )
    };
    if found == 0 {
        return None;
    }
    // SAFETY: the call succeeded, so the buffer starts with this structure. It points to a valid
    // identifier inside the buffer, whose last part is the level.
    unsafe {
        let label = &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let parts = *GetSidSubAuthorityCount(label.Label.Sid);
        let last = u32::from(parts).checked_sub(1)?;
        Some(*GetSidSubAuthority(label.Label.Sid, last))
    }
}

fn open(process: u32) -> Option<Handle> {
    // SAFETY: it takes plain numbers, and a wrong process only makes it fail.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process) };
    (!handle.is_null()).then_some(Handle(handle))
}

/// A handle that closes itself; null if there is none.
struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: this value owns the handle.
            unsafe { CloseHandle(self.0) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Process identifiers are multiples of four, so nobody has this one.
    const NOBODY: u32 = u32::MAX - 1;

    #[test]
    fn a_process_is_known_by_its_executable() {
        let own = std::env::current_exe().unwrap();
        assert_eq!(program_of(std::process::id()), own.to_str().unwrap());
        assert_eq!(program_of(NOBODY), format!("process {NOBODY}"));
    }

    #[test]
    fn keys_go_to_our_own_level_and_not_to_an_unknown_one() {
        // From low to system.
        let own = integrity_of(std::process::id());
        assert!(own.is_some_and(|level| (0x1000..=0x4000).contains(&level)));
        assert!(gets_our_keys(std::process::id()));
        assert!(!gets_our_keys(NOBODY));
    }
}
