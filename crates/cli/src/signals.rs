use std::sync::atomic::{AtomicI32, Ordering};

use adbuddy_core::process::Cancel;

static CANCEL_FD: AtomicI32 = AtomicI32::new(-1);

/// Undoes a parent's choice to ignore finished child programs, which programs inherit
/// and which would hide how adb ended.
pub fn notice_finished_children() {
    // SAFETY: restores the default action and installs no handler.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
}

/// Makes Ctrl-C and requests to stop cancel running work, so that child programs are
/// ended and the command still prints its result.
///
/// The returned value lives as long as the process, because a signal can arrive at any
/// time.
pub fn cancel_on_signal(cancel: Cancel) -> &'static Cancel {
    let cancel: &'static Cancel = Box::leak(Box::new(cancel));
    CANCEL_FD.store(cancel.signal_fd(), Ordering::Relaxed);
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: `handle` only loads an atomic and calls `write`, both allowed in a
        // signal handler, and the actions are fully initialized.
        unsafe {
            let mut previous: libc::sigaction = std::mem::zeroed();
            libc::sigaction(signal, std::ptr::null(), &mut previous);
            if previous.sa_sigaction == libc::SIG_IGN {
                // Started by something like nohup, which asked for this.
                continue;
            }
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handle as extern "C" fn(libc::c_int) as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
    cancel
}

extern "C" fn handle(_signal: libc::c_int) {
    let byte = [1u8];
    // SAFETY: the descriptor stays open for the life of the process.
    unsafe { libc::write(CANCEL_FD.load(Ordering::Relaxed), byte.as_ptr().cast(), 1) };
}
