//! Runs a program to completion with output limits, a deadline and cancellation, and
//! writes output under the same terms.

use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long to keep reading after the program exits while something it started still
/// holds its output open.
const DRAIN_LIMIT: Duration = Duration::from_millis(100);
/// How often to look for an exit while output is open.
const EXIT_CHECK: Duration = Duration::from_millis(25);
/// How long to wait for the kernel to end a killed program.
const KILL_WAIT: Duration = Duration::from_secs(2);
const STDERR_LIMIT: usize = 64 * 1024;

/// Taken while starting any program, from creating its pipes until it has them.
///
/// macOS marks a new pipe close-on-exec in a second step. Without this, a program started
/// by another thread in between would keep the pipe open for as long as it runs.
pub fn spawn_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Tells every running command to stop. Once requested it stays requested.
pub struct Cancel {
    // The byte written by `request` is never read, so every waiting command sees it.
    reader: PipeReader,
    writer: PipeWriter,
}

impl Cancel {
    pub fn new() -> io::Result<Self> {
        let (reader, writer) = io::pipe()?;
        set_nonblocking(writer.as_raw_fd())?;
        Ok(Self { reader, writer })
    }

    pub fn request(&self) {
        let _ = (&self.writer).write(&[1]);
    }

    /// For a signal handler, which may only call `write`. Writing one byte is a request.
    pub fn signal_fd(&self) -> RawFd {
        self.writer.as_raw_fd()
    }

    pub fn is_requested(&self) -> bool {
        let mut fds = [poll_fd(self.reader.as_raw_fd())];
        poll(&mut fds, Duration::ZERO).is_ok() && fds[0].revents != 0
    }

    /// Waits this long, or until it is requested. Returns whether it is.
    pub fn wait(&self, time: Duration) -> bool {
        let deadline = Instant::now() + time;
        let result = wait_until_ready(self.reader.as_fd(), libc::POLLIN, deadline, None);
        !matches!(result, Err(Stopped::TimedOut))
    }
}

/// Starts a program that outlives this one and its terminal.
pub(crate) fn spawn_detached(command: &mut Command) -> io::Result<Child> {
    // SAFETY: both calls may be made between fork and exec, and take no pointers.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGCHLD] {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    let _starting = spawn_lock();
    command.spawn()
}

/// A new file for what such a program says, which only this account can read.
pub(crate) fn create_log(of: &str) -> io::Result<(PathBuf, File)> {
    use std::os::unix::fs::OpenOptionsExt;
    let folder = std::env::temp_dir();
    for number in 0.. {
        let name = format!("adbuddy-{of}-{}-{number}.log", std::process::id());
        let path = folder.join(name);
        let mut options = File::options();
        match options
            .read(true)
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            file => return file.map(|file| (path, file)),
        }
    }
    unreachable!("there are more numbers than files")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Exited(i32),
    Signaled(i32),
    TimedOut,
    Canceled,
    TooMuchOutput,
}

#[derive(Debug)]
pub struct Output {
    pub ending: Ending,
    /// Everything received, whatever the ending.
    pub stdout: Vec<u8>,
    /// The first 64 KiB.
    pub stderr: Vec<u8>,
    /// How much stderr there was in total.
    pub stderr_bytes: u64,
}

impl Output {
    pub fn succeeded(&self) -> bool {
        self.ending == Ending::Exited(0)
    }
}

#[derive(Clone, Copy)]
pub struct Limits<'a> {
    pub deadline: Instant,
    /// The program is ended if it writes more than this.
    pub stdout: usize,
    pub cancel: &'a Cancel,
}

/// Runs `command` in its own process group with no input.
///
/// See [`run_with_input`].
pub fn run(command: &mut Command, limits: Limits) -> io::Result<Output> {
    run_with_input(command, Stdio::null(), limits)
}

/// Runs `command` in its own process group.
///
/// Whatever the ending, everything left in the group is killed. A program that moved to
/// its own session, as the adb server does, keeps running.
pub fn run_with_input(command: &mut Command, input: Stdio, limits: Limits) -> io::Result<Output> {
    let mut output = Output {
        ending: Ending::Canceled,
        stdout: Vec::new(),
        stderr: Vec::new(),
        stderr_bytes: 0,
    };
    if limits.cancel.is_requested() {
        return Ok(output);
    }
    let mut running = Running::start(command, input)?;
    let stopped = loop {
        match running.next(Some(limits.deadline), limits.cancel, EXIT_CHECK)? {
            Next::Output(bytes) => {
                let room = limits.stdout - output.stdout.len();
                output.stdout.extend(&bytes[..bytes.len().min(room)]);
                if bytes.len() > room {
                    break Some(Ending::TooMuchOutput);
                }
            }
            Next::OutputClosed => {}
            Next::Ended => break None,
            Next::TimedOut => break Some(Ending::TimedOut),
            Next::Canceled => break Some(Ending::Canceled),
        }
    };
    let ending = running.finish();
    output.ending = stopped.unwrap_or(ending);
    output.stderr = std::mem::take(&mut running.stderr);
    output.stderr_bytes = running.stderr_bytes;
    Ok(output)
}

/// A program whose output is handled as it arrives. Dropping it kills its group.
pub(crate) struct Running {
    group: Group,
    stdout: Option<ChildStdout>,
    stderr_pipe: Option<ChildStderr>,
    /// The first 64 KiB, or the last if `keeps_end`.
    pub(crate) stderr: Vec<u8>,
    pub(crate) keeps_end: bool,
    stderr_bytes: u64,
    drain_until: Option<Instant>,
    is_canceled: bool,
    was_asked_to_end: bool,
}

pub(crate) enum Next {
    Output(Vec<u8>),
    /// There will be no more output, though it may still run. Said once.
    OutputClosed,
    /// It exited, and its output has all been handed over.
    Ended,
    TimedOut,
    Canceled,
}

impl Running {
    /// Starts `command` in its own process group.
    pub(crate) fn start(command: &mut Command, input: Stdio) -> io::Result<Self> {
        let starting = spawn_lock();
        let child = command
            .process_group(0)
            .stdin(input)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        drop(starting);
        let mut group = Group {
            child,
            finished: false,
        };
        let stdout = group.child.stdout.take();
        let stderr_pipe = group.child.stderr.take();
        for fd in [
            stdout.as_ref().map(AsRawFd::as_raw_fd),
            stderr_pipe.as_ref().map(AsRawFd::as_raw_fd),
        ]
        .into_iter()
        .flatten()
        {
            set_nonblocking(fd)?;
        }
        Ok(Self {
            group,
            stdout,
            stderr_pipe,
            stderr: Vec::new(),
            keeps_end: false,
            stderr_bytes: 0,
            drain_until: None,
            is_canceled: false,
            was_asked_to_end: false,
        })
    }

    /// Waits for output, until `deadline`. The program keeps running if that passes, so the
    /// caller can go on. `exit_check` is how often to look for an exit while output is open.
    pub(crate) fn next(
        &mut self,
        deadline: Option<Instant>,
        cancel: &Cancel,
        exit_check: Duration,
    ) -> io::Result<Next> {
        loop {
            if self.is_canceled {
                return Ok(Next::Canceled);
            }
            let now = Instant::now();
            if self.drain_until.is_none() && has_exited(&self.group.child)? {
                self.drain_until = Some(now + DRAIN_LIMIT);
            }
            let open = self.stdout.is_some() || self.stderr_pipe.is_some();
            if let Some(until) = self.drain_until
                && (!open || now >= until)
            {
                return Ok(Next::Ended);
            }
            if deadline.is_some_and(|deadline| now >= deadline) {
                return Ok(Next::TimedOut);
            }

            let check = if !open {
                // The exit is moments away, so look again sooner.
                Duration::from_millis(1)
            } else if self.drain_until.is_some() {
                EXIT_CHECK
            } else {
                exit_check
            };
            let wait = deadline.map_or(check, |deadline| check.min(deadline - now));
            let canceling = if self.was_asked_to_end {
                -1
            } else {
                cancel.reader.as_raw_fd()
            };
            let mut fds = [
                poll_fd(canceling),
                poll_fd(self.stdout.as_ref().map_or(-1, AsRawFd::as_raw_fd)),
                poll_fd(self.stderr_pipe.as_ref().map_or(-1, AsRawFd::as_raw_fd)),
            ];
            poll(&mut fds, wait)?;
            // Output which has already arrived is handed over first.
            self.is_canceled = fds[0].revents != 0;
            if fds[2].revents != 0
                && let Some(pipe) = &mut self.stderr_pipe
            {
                match read_some(pipe)? {
                    Chunk::Data(bytes) => {
                        self.stderr_bytes += bytes.len() as u64;
                        self.stderr.extend(bytes);
                        let excess = self.stderr.len().saturating_sub(STDERR_LIMIT);
                        if self.keeps_end {
                            self.stderr.drain(..excess);
                        } else {
                            self.stderr.truncate(STDERR_LIMIT);
                        }
                    }
                    Chunk::Closed => self.stderr_pipe = None,
                    Chunk::Nothing => {}
                }
            }
            if fds[1].revents != 0
                && let Some(pipe) = &mut self.stdout
            {
                match read_some(pipe)? {
                    Chunk::Data(bytes) => return Ok(Next::Output(bytes)),
                    Chunk::Closed => {
                        self.stdout = None;
                        return Ok(Next::OutputClosed);
                    }
                    Chunk::Nothing => {}
                }
            }
        }
    }

    pub(crate) fn id(&self) -> u32 {
        self.group.child.id()
    }

    /// Asks the program itself, and not what it started, to come to an end. After this,
    /// [`Running::next`] goes on as if nobody had canceled.
    pub(crate) fn ask_to_end(&mut self) {
        self.is_canceled = false;
        self.was_asked_to_end = true;
        // SAFETY: `kill` takes no pointers. The program has not been reaped, so its ID is
        // still its own.
        unsafe { libc::kill(self.id() as i32, libc::SIGTERM) };
    }

    /// Kills what is left of the group, and says how the program itself ended.
    pub(crate) fn finish(&mut self) -> Ending {
        match self.group.finish() {
            Some(status) => match status.signal() {
                Some(signal) => Ending::Signaled(signal),
                None => Ending::Exited(status.code().unwrap_or(-1)),
            },
            None => Ending::TimedOut,
        }
    }
}

/// Why reading or writing stopped early.
#[derive(Debug)]
pub enum Stopped {
    TimedOut,
    Canceled,
    Failed(io::Error),
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Stopped::TimedOut => f.write_str("it took too long"),
            Stopped::Canceled => f.write_str("it was canceled"),
            Stopped::Failed(error) => error.fmt(f),
        }
    }
}

/// Waits until `fd` is ready for `events`, such as `POLLIN`.
pub(crate) fn wait_until_ready(
    fd: BorrowedFd,
    events: libc::c_short,
    deadline: Instant,
    cancel: Option<&Cancel>,
) -> std::result::Result<(), Stopped> {
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(Stopped::TimedOut);
        }
        let mut fds = [
            poll_fd(cancel.map_or(-1, |cancel| cancel.reader.as_raw_fd())),
            libc::pollfd {
                fd: fd.as_raw_fd(),
                events,
                revents: 0,
            },
        ];
        poll(&mut fds, deadline - now).map_err(Stopped::Failed)?;
        if fds[0].revents != 0 {
            return Err(Stopped::Canceled);
        }
        if fds[1].revents != 0 {
            return Ok(());
        }
    }
}

/// Writes all of `bytes`, giving up at the deadline or on cancellation even if whoever
/// holds the other end of a pipe never reads.
pub fn write_all(
    output: BorrowedFd,
    mut bytes: &[u8],
    deadline: Instant,
    cancel: Option<&Cancel>,
) -> std::result::Result<(), Stopped> {
    write_rest(output, &mut bytes, deadline, cancel)
}

/// As [`write_all`], and leaves in `bytes` what was not written.
pub fn write_rest(
    output: BorrowedFd,
    bytes: &mut &[u8],
    deadline: Instant,
    cancel: Option<&Cancel>,
) -> std::result::Result<(), Stopped> {
    while !bytes.is_empty() {
        wait_until_ready(output, libc::POLLOUT, deadline, cancel)?;
        // A pipe that is ready has room for this much, so the write cannot block. Making
        // the pipe nonblocking instead would affect every program that shares it.
        let length = bytes.len().min(libc::PIPE_BUF);
        // SAFETY: the pointer and length describe the start of `bytes`.
        let written = unsafe { libc::write(output.as_raw_fd(), bytes.as_ptr().cast(), length) };
        if written >= 0 {
            *bytes = &bytes[written as usize..];
        } else {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(Stopped::Failed(error));
            }
        }
    }
    Ok(())
}

/// Kills the group even when `run` returns early with an error.
struct Group {
    child: Child,
    finished: bool,
}

impl Group {
    fn finish(&mut self) -> Option<std::process::ExitStatus> {
        self.finished = true;
        // The leader has not been reaped, so its ID still belongs to this group. Killing
        // after reaping could hit an unrelated group that was given the same ID.
        // SAFETY: `kill` takes no pointers.
        unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) };
        let give_up = Instant::now() + KILL_WAIT;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) if Instant::now() < give_up => {
                    std::thread::sleep(Duration::from_millis(2))
                }
                _ => return None,
            }
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if !self.finished {
            self.finish();
        }
    }
}

enum Chunk {
    Data(Vec<u8>),
    Closed,
    Nothing,
}

fn read_some(pipe: &mut impl Read) -> io::Result<Chunk> {
    let mut buffer = vec![0; 64 * 1024];
    match pipe.read(&mut buffer) {
        Ok(0) => Ok(Chunk::Closed),
        Ok(count) => {
            buffer.truncate(count);
            Ok(Chunk::Data(buffer))
        }
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            Ok(Chunk::Nothing)
        }
        Err(error) => Err(error),
    }
}

/// Whether the program has exited, leaving it unreaped.
fn has_exited(child: &Child) -> io::Result<bool> {
    loop {
        // SAFETY: an all-zero `siginfo_t` is valid, and `waitid` only writes to it.
        let (result, pid) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let result = libc::waitid(
                libc::P_PID,
                child.id() as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            );
            (result, info.si_pid())
        };
        if result == 0 {
            return Ok(pid != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn poll_fd(fd: RawFd) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

/// Waits for any descriptor. Being interrupted by a signal counts as nothing ready.
fn poll(fds: &mut [libc::pollfd], wait: Duration) -> io::Result<()> {
    let milliseconds = wait.as_micros().div_ceil(1000) as i32;
    // SAFETY: the pointer and length describe `fds`, which outlives the call.
    let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, milliseconds) };
    if result < 0 {
        let error = io::Error::last_os_error();
        for fd in fds {
            fd.revents = 0;
        }
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    Ok(())
}

fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    // SAFETY: callers pass a descriptor they own and keep open during this call.
    let fd = unsafe { BorrowedFd::borrow_raw(fd) };
    // SAFETY: `fcntl` with these commands takes no pointers.
    unsafe {
        let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
        if flags < 0 || libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn run_with(script: &str, timeout: Duration, stdout: usize, cancel: &Cancel) -> Output {
        run(
            &mut shell(script),
            Limits {
                deadline: Instant::now() + timeout,
                stdout,
                cancel,
            },
        )
        .unwrap()
    }

    fn run_script(script: &str, timeout: Duration) -> Output {
        run_with(script, timeout, 1 << 20, &Cancel::new().unwrap())
    }

    const LONG: Duration = Duration::from_secs(20);

    /// Whether a process is running. One that has exited but is not yet reaped by its new
    /// parent still answers `kill`, so give it a moment.
    fn is_gone(pid: &str) -> bool {
        let pid: i32 = pid.trim().parse().unwrap();
        for _ in 0..200 {
            // SAFETY: signal 0 only checks that the process exists.
            if unsafe { libc::kill(pid, 0) } != 0 {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    fn text(bytes: &[u8]) -> &str {
        std::str::from_utf8(bytes).unwrap()
    }

    #[test]
    fn reports_output_and_exit_code() {
        let output = run_script("echo out; echo err >&2; exit 3", LONG);
        assert_eq!(output.ending, Ending::Exited(3));
        assert_eq!(output.stdout, b"out\n");
        assert_eq!(output.stderr, b"err\n");
    }

    #[test]
    fn reports_a_signal() {
        let output = run_script("kill -9 $$", LONG);
        assert_eq!(output.ending, Ending::Signaled(9));
    }

    /// Reads as somebody does who is busy after the first output, and returns all of it.
    fn read_late(script: &str) -> (Vec<u8>, Vec<u8>) {
        let cancel = Cancel::new().unwrap();
        let mut running = Running::start(&mut shell(script), Stdio::null()).unwrap();
        let mut received = Vec::new();
        loop {
            match running.next(None, &cancel, EXIT_CHECK).unwrap() {
                Next::Output(bytes) => {
                    received.extend(bytes);
                    std::thread::sleep(DRAIN_LIMIT * 3);
                }
                Next::OutputClosed => {}
                Next::Ended => return (received, std::mem::take(&mut running.stderr)),
                _ => panic!("nobody asked for that"),
            }
        }
    }

    #[test]
    fn a_busy_reader_still_gets_the_last_output() {
        let script = "echo first; sleep 0.05; head -c 65000 /dev/zero; echo last; echo why >&2";
        let (output, errors) = read_late(script);
        assert_eq!(output.len(), 6 + 65_000 + 5);
        assert!(output.ends_with(b"last\n"));
        assert_eq!(text(&errors), "why\n");
    }

    #[test]
    fn a_program_that_is_asked_to_end_can_still_finish() {
        let cancel = Cancel::new().unwrap();
        let script =
            "trap 'sleep 0.2; echo saved; exit 4' TERM; echo ready; while :; do sleep 0.05; done";
        let mut running = Running::start(&mut shell(script), Stdio::null()).unwrap();
        let limit = Some(Instant::now() + LONG);
        let mut said = Vec::new();
        loop {
            match running.next(limit, &cancel, EXIT_CHECK).unwrap() {
                Next::Output(bytes) => {
                    said.extend(bytes);
                    if said == b"ready\n" {
                        cancel.request();
                    }
                }
                Next::Canceled => running.ask_to_end(),
                Next::OutputClosed => {}
                Next::Ended => break,
                Next::TimedOut => panic!("it goes on"),
            }
        }
        assert_eq!(text(&said), "ready\nsaved\n");
        assert_eq!(running.finish(), Ending::Exited(4));
    }

    #[test]
    fn gives_the_program_no_input() {
        assert!(run_script("cat", LONG).succeeded());
    }

    #[test]
    fn reads_more_than_a_pipe_holds_from_both_streams() {
        let output = run_script(
            "head -c 300000 /dev/zero; head -c 300000 /dev/zero >&2",
            LONG,
        );
        assert!(output.succeeded());
        assert_eq!(output.stdout.len(), 300_000);
        assert_eq!(output.stderr.len(), STDERR_LIMIT);
        assert_eq!(output.stderr_bytes, 300_000);
    }

    #[test]
    fn ends_a_program_that_writes_too_much() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("pid");
        let output = run_with(
            &format!("echo $$ > '{}'; exec cat /dev/zero", file.display()),
            LONG,
            1000,
            &Cancel::new().unwrap(),
        );
        assert_eq!(output.ending, Ending::TooMuchOutput);
        assert_eq!(output.stdout.len(), 1000);
        assert!(is_gone(&std::fs::read_to_string(file).unwrap()));
    }

    #[test]
    fn exactly_the_limit_is_allowed() {
        let output = run_with("printf 12345", LONG, 5, &Cancel::new().unwrap());
        assert!(output.succeeded());
        assert_eq!(output.stdout, b"12345");
    }

    #[test]
    fn deadline_kills_the_whole_group_and_keeps_output() {
        let output = run_script(
            "trap '' TERM; sleep 60 & echo $!; wait",
            Duration::from_secs(2),
        );
        assert_eq!(output.ending, Ending::TimedOut);
        assert!(is_gone(text(&output.stdout)));
    }

    #[test]
    fn deadline_applies_after_output_closes() {
        let output = run_script(
            "exec >/dev/null 2>&1; exec sleep 60",
            Duration::from_millis(300),
        );
        assert_eq!(output.ending, Ending::TimedOut);
    }

    #[test]
    fn a_leftover_child_neither_delays_the_result_nor_survives() {
        let start = Instant::now();
        let output = run_script("sleep 60 & echo $!", LONG);
        assert!(output.succeeded());
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "waited for the child"
        );
        assert!(is_gone(text(&output.stdout)));
    }

    #[test]
    fn a_program_in_its_own_session_survives() {
        // The adb server does this when a command starts it.
        let output = run_script(
            "perl -MPOSIX -e 'if (my $p = fork) { waitpid($p, 1); sleep 1; print $p; exit } \
             setsid; open STDOUT, \">/dev/null\"; open STDERR, \">/dev/null\"; exec \"sleep\", \"60\"'",
            LONG,
        );
        let pid: i32 = text(&output.stdout).parse().unwrap();
        // SAFETY: signals the `sleep` this test started.
        let killed = unsafe { libc::kill(pid, libc::SIGKILL) };
        assert_eq!(killed, 0, "it did not survive");
    }

    #[test]
    fn cancel_ends_every_running_command() {
        let cancel = Cancel::new().unwrap();
        std::thread::scope(|scope| {
            let runs: Vec<_> = (0..3)
                .map(|_| scope.spawn(|| run_with("echo $$; exec sleep 60", LONG, 100, &cancel)))
                .collect();
            std::thread::sleep(Duration::from_millis(300));
            cancel.request();
            for run in runs {
                let output = run.join().unwrap();
                assert_eq!(output.ending, Ending::Canceled);
                assert!(output.stdout.is_empty() || is_gone(text(&output.stdout)));
            }
        });
        let late = run_with("echo ran", LONG, 100, &cancel);
        assert_eq!(late.ending, Ending::Canceled);
        assert!(late.stdout.is_empty(), "started after cancellation");
    }

    #[test]
    fn a_missing_program_is_an_error() {
        let cancel = Cancel::new().unwrap();
        let limits = Limits {
            deadline: Instant::now() + LONG,
            stdout: 1,
            cancel: &cancel,
        };
        assert!(run(&mut Command::new("/no/such/program"), limits).is_err());
    }
}
