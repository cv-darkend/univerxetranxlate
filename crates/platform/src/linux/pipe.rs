//! Pipes to other applications, which may never answer.

use std::io::{ErrorKind, PipeReader, PipeWriter, Read, Write};
use std::os::fd::AsFd;
use std::time::Instant;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::{Errno, ioctl_fionbio};

/// More than any text that is worth a translation; the rest is not read.
const MAX_BYTES: usize = 1024 * 1024;

/// Waits until `fd` is ready, or fails with [`Errno::TIMEDOUT`]. Without a deadline it waits as
/// long as it takes.
pub fn wait_for(fd: impl AsFd, ready: PollFlags, deadline: Option<Instant>) -> Result<(), Errno> {
    loop {
        let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
        let left = left.map(|left| Timespec {
            tv_sec: left.as_secs() as i64,
            tv_nsec: left.subsec_nanos().into(),
        });
        match poll(&mut [PollFd::new(&fd, ready)], left.as_ref()) {
            Ok(0) => return Err(Errno::TIMEDOUT),
            Err(Errno::INTR) => {}
            result => return result.map(drop),
        }
    }
}

/// Reads all that an application writes, until it closes its end.
pub fn read_all(mut pipe: PipeReader, deadline: Instant) -> Result<Vec<u8>, Errno> {
    let mut content = Vec::new();
    let mut piece = [0; 64 * 1024];
    while content.len() < MAX_BYTES {
        wait_for(&pipe, PollFlags::IN, Some(deadline))?;
        match pipe.read(&mut piece) {
            Ok(0) => break,
            Ok(length) => content.extend_from_slice(&piece[..length]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(error) => return Err(Errno::from_io_error(&error).unwrap_or(Errno::IO)),
        }
    }
    content.truncate(MAX_BYTES);
    Ok(content)
}

/// Writes everything, unless the application stops reading.
pub fn write_all(mut pipe: PipeWriter, mut content: &[u8], deadline: Instant) -> Result<(), Errno> {
    ioctl_fionbio(&pipe, true)?;
    while !content.is_empty() {
        wait_for(&pipe, PollFlags::OUT, Some(deadline))?;
        match pipe.write(content) {
            Ok(length) => content = &content[length..],
            Err(error)
                if matches!(error.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
            Err(error) => return Err(Errno::from_io_error(&error).unwrap_or(Errno::IO)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::thread;
    use std::time::Duration;

    use super::*;

    fn soon() -> Instant {
        Instant::now() + Duration::from_millis(100)
    }

    fn later() -> Instant {
        Instant::now() + Duration::from_secs(20)
    }

    #[test]
    fn what_arrives_in_pieces_is_read_until_the_other_end_closes() {
        let (reader, mut writer) = io::pipe().unwrap();
        let other = thread::spawn(move || {
            for piece in ["hola ", "mundo"] {
                writer.write_all(piece.as_bytes()).unwrap();
                thread::sleep(Duration::from_millis(20));
            }
        });
        assert_eq!(read_all(reader, later()), Ok(b"hola mundo".to_vec()));
        other.join().unwrap();
    }

    #[test]
    fn an_application_that_never_answers_is_not_waited_for() {
        let (reader, writer) = io::pipe().unwrap();
        assert_eq!(read_all(reader, soon()), Err(Errno::TIMEDOUT));
        drop(writer);
    }

    #[test]
    fn an_application_that_answers_too_slowly_is_not_waited_for_either() {
        let (reader, mut writer) = io::pipe().unwrap();
        let other = thread::spawn(move || {
            while writer.write_all(b"a").is_ok() {
                thread::sleep(Duration::from_millis(5));
            }
        });
        assert_eq!(read_all(reader, soon()), Err(Errno::TIMEDOUT));
        other.join().unwrap();
    }

    #[test]
    fn an_endless_text_is_cut() {
        let (reader, mut writer) = io::pipe().unwrap();
        let other = thread::spawn(move || while writer.write_all(&[b'a'; 4096]).is_ok() {});
        let read = read_all(reader, later()).unwrap();
        assert_eq!(read, vec![b'a'; MAX_BYTES]);
        other.join().unwrap();
    }

    #[test]
    fn a_long_text_is_written_in_full() {
        let (mut reader, writer) = io::pipe().unwrap();
        let other = thread::spawn(move || {
            let mut read = Vec::new();
            reader.read_to_end(&mut read).unwrap();
            read
        });
        let text = vec![b'a'; 300_000];
        assert_eq!(write_all(writer, &text, later()), Ok(()));
        assert!(other.join().unwrap() == text, "it got another text");
    }

    #[test]
    fn an_application_that_does_not_read_its_paste_is_not_waited_for() {
        let (reader, writer) = io::pipe().unwrap();
        let text = vec![b'a'; 300_000];
        assert_eq!(write_all(writer, &text, soon()), Err(Errno::TIMEDOUT));
        drop(reader);
        let (reader, writer) = io::pipe().unwrap();
        drop(reader);
        assert_eq!(write_all(writer, &text, later()), Err(Errno::PIPE));
    }
}
