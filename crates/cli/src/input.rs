//! Ends a command when whoever started it is gone.
//!
//! The input of a program that was started by an app closes when the app ends, however it does.

use std::io::{ErrorKind, IsTerminal, Read};
use std::os::fd::AsRawFd;

use adbuddy_core::process::Cancel;

/// Requests `cancel` when the input closes, after calling `closed`. Reading from a terminal
/// would stop a background job, and people have Ctrl-C.
pub fn cancel_when_closed(cancel: &'static Cancel, closed: impl FnOnce() + Send + 'static) {
    if std::io::stdin().is_terminal() {
        return;
    }
    std::thread::spawn(move || {
        wait_until_closed();
        closed();
        cancel.request();
    });
}

/// Whether somebody can close the input. Agents and scripts often give a command `/dev/null`
/// instead, which is at its end from the start.
pub fn can_close() -> bool {
    // SAFETY: an all-zero `stat` is valid, and `fstat` only writes to it.
    let mode = unsafe {
        let mut status: libc::stat = std::mem::zeroed();
        if libc::fstat(std::io::stdin().as_raw_fd(), &mut status) != 0 {
            return false;
        }
        status.st_mode
    };
    matches!(mode & libc::S_IFMT, libc::S_IFIFO | libc::S_IFSOCK)
}

fn wait_until_closed() {
    read(|_| {});
}

/// Hands over each line, and returns when the input has closed.
pub fn read_lines(mut each: impl FnMut(Vec<u8>)) {
    let mut line = Vec::new();
    read(|mut bytes| {
        while let Some(end) = bytes.iter().position(|byte| *byte == b'\n') {
            line.extend(&bytes[..end]);
            each(std::mem::take(&mut line));
            bytes = &bytes[end + 1..];
        }
        line.extend(bytes);
    });
    if !line.is_empty() {
        each(line);
    }
}

fn read(mut each: impl FnMut(&[u8])) {
    let mut input = std::io::stdin().lock();
    let mut buffer = [0; 16 * 1024];
    loop {
        match input.read(&mut buffer) {
            Ok(0) => return,
            Ok(count) => each(&buffer[..count]),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            // Whoever shares the input made it nonblocking.
            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Err(_) => return,
        }
    }
}
