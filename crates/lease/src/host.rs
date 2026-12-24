//! What this Mac's kernel says about running programs.

use std::ffi::{CStr, c_int, c_void};
use std::io;
use std::mem::{MaybeUninit, size_of};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use adbuddy_core::process::{self, Cancel, Limits};

use crate::records::Identity;
use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub identity: Identity,
    pub pgid: u64,
    /// The program it runs, with symbolic links resolved.
    pub path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lookup {
    /// No such process, or one that has exited and only waits to be collected.
    Gone,
    /// It runs as another account, which may be a program of ours that runs as root.
    Hidden,
    Running(Process),
}

/// Leases rely on how the emulator runs on these Macs. Asks the hardware, because a
/// program built for Intel Macs runs here too.
pub fn is_apple_silicon() -> bool {
    let mut answer: c_int = 0;
    let mut size = size_of::<c_int>();
    // SAFETY: the kernel writes at most `size` bytes to `answer`.
    let result = unsafe {
        libc::sysctlbyname(
            c"hw.optional.arm64".as_ptr(),
            (&raw mut answer).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    result == 0 && answer == 1
}

/// What this Mac calls itself.
pub fn name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: the pointer and length describe `buffer`, less a byte that stays NUL.
    unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len() - 1) };
    let end = buffer.iter().position(|byte| *byte == 0).unwrap_or(0);
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

pub fn look_up(pid: u64) -> Lookup {
    // Zero and negative numbers mean groups to `kill`.
    let Some(pid) = i32::try_from(pid).ok().filter(|pid| *pid > 0) else {
        return Lookup::Gone;
    };
    let mut info = MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = size_of::<libc::proc_bsdinfo>() as c_int;
    // SAFETY: the kernel writes at most `size` bytes to `info`.
    let written = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if written != size {
        // For an exited process, collected or not, the reason is that there is none.
        let refused = io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        return if refused {
            Lookup::Hidden
        } else {
            Lookup::Gone
        };
    }
    // SAFETY: the kernel filled all of it.
    let info = unsafe { info.assume_init() };
    if info.pbi_status == libc::SZOMB {
        return Lookup::Gone;
    }
    Lookup::Running(Process {
        identity: Identity {
            pid: pid as u64,
            start_sec: info.pbi_start_tvsec,
            start_usec: info.pbi_start_tvusec,
        },
        pgid: info.pbi_pgid.into(),
        path: program_path(pid),
    })
}

fn program_path(pid: c_int) -> Option<PathBuf> {
    let mut buffer = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the pointer and length describe `buffer`.
    let length =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    buffer.truncate(usize::try_from(length).ok().filter(|length| *length > 0)?);
    Some(String::from_utf8_lossy(&buffer).into_owned().into())
}

/// Names this boot of the Mac. A process recorded under another one is gone.
pub fn boot_id() -> Result<String> {
    let mut buffer = [0u8; 128];
    let mut size = buffer.len();
    // SAFETY: the name is a C string, and `size` holds the length of `buffer`.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    let failed =
        |message: String| Error::CannotTell(format!("Cannot read the Mac's boot ID: {message}"));
    if result != 0 {
        return Err(failed(io::Error::last_os_error().to_string()));
    }
    // Without the NUL that ends it, as other tools record it.
    let id = CStr::from_bytes_until_nul(&buffer)
        .ok()
        .and_then(|id| id.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if id.is_empty() {
        return Err(failed("it is empty".into()));
    }
    Ok(id.to_owned())
}

/// A running process as `ps` lists it, whichever account it belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub pid: u64,
    pub pgid: u64,
    pub args: String,
}

/// Every running process. Ones that have exited are left out.
pub fn processes(cancel: Option<&Cancel>) -> Result<Vec<Listed>> {
    let failed = |message: String| Error::CannotTell(format!("Cannot list processes: {message}"));
    let never = Cancel::new().map_err(|error| failed(error.to_string()))?;
    let output = process::run(
        Command::new("/bin/ps").args(["-axww", "-o", "pid=,pgid=,stat=,args="]),
        Limits {
            deadline: Instant::now() + Duration::from_secs(10),
            stdout: 16 * 1024 * 1024,
            cancel: cancel.unwrap_or(&never),
        },
    )
    .map_err(|error| failed(error.to_string()))?;
    match output.ending {
        process::Ending::Canceled => return Err(Error::Canceled),
        _ if !output.succeeded() => return Err(failed(format!("ps ended {:?}", output.ending))),
        _ => {}
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(parse_ps_line)
        .collect())
}

fn parse_ps_line(line: &str) -> Option<Listed> {
    let (pid, rest) = line.trim_start().split_once(char::is_whitespace)?;
    let (pgid, rest) = rest.trim_start().split_once(char::is_whitespace)?;
    let (status, args) = rest.trim_start().split_once(char::is_whitespace)?;
    if status.starts_with('Z') {
        return None;
    }
    Some(Listed {
        pid: pid.parse().ok()?,
        pgid: pgid.parse().ok()?,
        args: args.trim_start().into(),
    })
}

/// This account's processes that listen on 127.0.0.1 at `port`. Other accounts' cannot be
/// seen, so finding none does not mean that nothing listens.
pub fn listeners(port: u16) -> Result<Vec<u64>> {
    let mut found = Vec::new();
    for pid in own_pids()? {
        // A process that ends during the scan listens to nothing.
        let sockets = descriptors(pid)
            .into_iter()
            .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32);
        for fd in sockets {
            if socket(pid, fd.proc_fd).is_some_and(|socket| socket.listens_at(port)) {
                found.push(pid as u64);
                break;
            }
        }
    }
    Ok(found)
}

const PROC_UID_ONLY: u32 = 4;

fn own_pids() -> Result<Vec<c_int>> {
    let mut pids: Vec<c_int> = vec![0; 4096];
    loop {
        let size = (pids.len() * size_of::<c_int>()) as c_int;
        // SAFETY: the pointer and size describe `pids`. `getuid` always succeeds.
        let written = unsafe {
            libc::proc_listpids(
                PROC_UID_ONLY,
                libc::getuid(),
                pids.as_mut_ptr().cast(),
                size,
            )
        };
        if written <= 0 {
            let error = io::Error::last_os_error();
            return Err(Error::CannotTell(format!("Cannot list processes: {error}")));
        }
        if written < size {
            pids.truncate(written as usize / size_of::<c_int>());
            pids.retain(|pid| *pid > 0);
            return Ok(pids);
        }
        pids = vec![0; pids.len() * 2];
    }
}

fn descriptors(pid: c_int) -> Vec<libc::proc_fdinfo> {
    let empty = libc::proc_fdinfo {
        proc_fd: 0,
        proc_fdtype: 0,
    };
    let mut fds = vec![empty; 256];
    loop {
        let size = (fds.len() * size_of::<libc::proc_fdinfo>()) as c_int;
        // SAFETY: the pointer and size describe `fds`.
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDLISTFDS,
                0,
                fds.as_mut_ptr().cast::<c_void>(),
                size,
            )
        };
        if written < size {
            fds.truncate(written.max(0) as usize / size_of::<libc::proc_fdinfo>());
            return fds;
        }
        fds = vec![empty; fds.len() * 2];
    }
}

/// The parts used here of `struct socket_fdinfo` in macOS's `sys/proc_info.h`.
#[repr(C)]
#[derive(Clone, Copy)]
struct SocketInfo {
    _before_kind: [u8; 256],
    kind: c_int,
    _before_port: [u8; 8],
    /// In network byte order, in the low 16 bits.
    local_port: c_int,
    _before_family: [u8; 16],
    family: u8,
    _before_address: [u8; 35],
    local_ipv4: [u8; 4],
    _before_state: [u8; 16],
    tcp_state: c_int,
    _rest: [u8; 444],
}

const _: () = assert!(size_of::<SocketInfo>() == 792);

impl SocketInfo {
    fn listens_at(&self, port: u16) -> bool {
        const TCP: c_int = 2;
        const LISTEN: c_int = 1;
        const IPV4: u8 = 1;
        self.kind == TCP
            && self.tcp_state == LISTEN
            && self.family & IPV4 != 0
            && self.local_ipv4 == [127, 0, 0, 1]
            && u16::from_be(self.local_port as u16) == port
    }
}

fn socket(pid: c_int, fd: c_int) -> Option<SocketInfo> {
    const PROC_PIDFDSOCKETINFO: c_int = 3;
    let mut info = MaybeUninit::<SocketInfo>::uninit();
    let size = size_of::<SocketInfo>() as c_int;
    // SAFETY: the kernel writes at most `size` bytes to `info`.
    let written = unsafe {
        libc::proc_pidfdinfo(
            pid,
            fd,
            PROC_PIDFDSOCKETINFO,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    // SAFETY: the kernel filled all of it, and any bytes are a valid `SocketInfo`.
    (written == size).then(|| unsafe { info.assume_init() })
}
