//! Starts a program that is on record before it may run.
//!
//! Between them, the record and the lock always account for an emulator:
//!
//! 1. A child process is made, which holds the lock too and waits for permission.
//! 2. The caller saves which process it is, then saves that permission was given.
//! 3. The child gets permission and becomes the program, which lets go of the lock.
//!
//! If the caller dies before step 3, the child ends without running the program. If it
//! dies later, the record already names the program.

use std::ffi::{OsString, c_int};
use std::fs::OpenOptions;
use std::io::{self, PipeReader, Read, Write};
use std::mem::size_of;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

use adbuddy_core::process::spawn_lock;

use crate::host::{Lookup, look_up};
use crate::records::LaunchProcess;
use crate::store::Section;
use crate::{Error, Result};

/// The exit code of a child that was refused permission.
const REFUSED: c_int = 3;

const LAST_SIGNAL: c_int = libc::SIGUSR2;

pub struct Program {
    /// An absolute path.
    pub path: PathBuf,
    pub args: Vec<OsString>,
    /// Added to this process's environment.
    pub env: Vec<(OsString, OsString)>,
    /// Its output is added to this file.
    pub log: PathBuf,
}

/// Saves the progress of a launch. If either fails, the program does not run.
pub trait Journal {
    /// The process exists and waits. It keeps this identity when it becomes the program.
    fn identified(&mut self, process: LaunchProcess) -> Result<()>;
    /// Permission is about to be given.
    fn granted(&mut self) -> Result<()>;
}

#[derive(Debug)]
pub enum Outcome {
    /// It never became the program, for this reason.
    ExecFailed(io::Error),
    /// It was let go and reported no failure.
    PossiblyLaunched(Launched),
}

/// A program this process started, which outlives it.
#[derive(Debug)]
pub struct Launched(Child);

impl Launched {
    /// Whether it has ended. A caller that keeps running has to ask now and then: until it
    /// does, the ended program stays in the process table.
    pub fn has_ended(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(Some(_)) | Err(_))
    }
}

impl Section<'_> {
    pub fn launch(&self, program: &Program, journal: &mut dyn Journal) -> Result<Outcome> {
        let failed = |step: &str, error: io::Error| {
            Error::LaunchFailed(format!(
                "Cannot start {}: {step}: {error}",
                program.path.display()
            ))
        };
        if !program.path.is_absolute() {
            return Err(Error::LaunchFailed(format!(
                "{} is not an absolute path.",
                program.path.display()
            )));
        }
        let log = OpenOptions::new()
            .append(true)
            .create(true)
            .mode(0o600)
            .open(&program.log)
            .map_err(|error| failed("its log", error))?;
        let mut command = Command::new(&program.path);
        command
            .args(&program.args)
            .envs(program.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|error| failed("its log", error))?)
            .stderr(log);

        // Nobody else may start a program until the child has closed what it must not keep.
        // A copy of the permission pipe in, say, an adb server would leave the child
        // waiting, with the lock, after this process died.
        let starting = spawn_lock();
        let pipes = io::pipe().and_then(|ready| Ok((ready, io::pipe()?)));
        let ((ready, say_ready), (permission, permit)) =
            pipes.map_err(|error| failed("a pipe", error))?;
        let descriptors = open_descriptors().map_err(|error| failed("its files", error))?;
        let mut gate = Gate {
            ready: say_ready,
            permission,
            permit: permit.as_raw_fd(),
            descriptors,
        };
        // SAFETY: `Gate::pass` runs between fork and exec, and only makes system calls that
        // are allowed there. It does not allocate or take locks.
        unsafe { command.pre_exec(move || gate.pass()) };

        std::thread::scope(|scope| {
            // `spawn` returns only once the child has become the program or has ended, so
            // it needs its own thread. Dropping `command` there closes the child's ends of
            // the pipes, which ends the wait below if the child never got going.
            let spawning = scope.spawn(move || {
                let mut command = command;
                command.spawn()
            });
            let spawned = || {
                spawning
                    .join()
                    .unwrap_or_else(|_| Err(io::ErrorKind::Other.into()))
            };

            let pid = read_pid(ready);
            drop(starting);
            let recorded = pid
                .ok_or_else(|| Error::LaunchFailed("The new process did not start.".into()))
                .and_then(|pid| match look_up(pid) {
                    Lookup::Running(process) if process.pgid == pid => Ok(LaunchProcess {
                        identity: process.identity,
                        pgid: process.pgid,
                    }),
                    _ => Err(Error::LaunchFailed(
                        "The new process cannot be identified.".into(),
                    )),
                })
                .and_then(|process| journal.identified(process))
                .and_then(|()| journal.granted());
            if let Err(error) = recorded {
                // Closing the pipe refuses permission. The child then ends.
                drop(permit);
                return Err(match spawned() {
                    Ok(mut child) => {
                        let _ = child.wait();
                        error
                    }
                    Err(cause) if pid.is_none() => failed("the new process", cause),
                    Err(_) => error,
                });
            }
            // If the child is gone this fails, and like any launch that may have happened,
            // it is for the caller to find out.
            let _ = (&permit).write_all(&[1]);
            Ok(match spawned() {
                Ok(child) => Outcome::PossiblyLaunched(Launched(child)),
                Err(error) => Outcome::ExecFailed(error),
            })
        })
    }
}

/// What the child does before it may become the program.
struct Gate {
    ready: io::PipeWriter,
    permission: PipeReader,
    /// The parent's end. The child has to close its copy, or it would wait on itself.
    permit: RawFd,
    /// Room for the child's list of open files, which it cannot allocate itself.
    descriptors: Vec<libc::proc_fdinfo>,
}

impl Gate {
    fn pass(&mut self) -> io::Result<()> {
        // SAFETY: these calls take no pointers, except `sigprocmask`, which reads `none`.
        unsafe {
            // Its own session, and so its own group, out of reach of the terminal.
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            // The caller's handlers and ignored signals are its own business.
            for signal in 1..=LAST_SIGNAL {
                libc::signal(signal, libc::SIG_DFL);
            }
            let mut none = std::mem::zeroed();
            libc::sigemptyset(&mut none);
            libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
            libc::close(self.permit);
        }
        self.close_all_on_exec()?;
        self.ready.write_all(&std::process::id().to_ne_bytes())?;
        let mut byte = [0];
        loop {
            match self.permission.read(&mut byte) {
                Ok(1) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                // SAFETY: ends the child at once, without running the parent's exit code.
                _ => unsafe { libc::_exit(REFUSED) },
            }
        }
    }

    /// The program gets stdin, stdout and stderr, and above all not the lock.
    fn close_all_on_exec(&mut self) -> io::Result<()> {
        let size = (self.descriptors.len() * size_of::<libc::proc_fdinfo>()) as c_int;
        // SAFETY: the pointer and size describe `descriptors`.
        let written = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                self.descriptors.as_mut_ptr().cast(),
                size,
            )
        };
        if written <= 0 {
            return Err(io::Error::last_os_error());
        }
        if written >= size {
            return Err(io::Error::from_raw_os_error(libc::EMFILE));
        }
        let count = written as usize / size_of::<libc::proc_fdinfo>();
        for descriptor in &self.descriptors[..count] {
            let fd = descriptor.proc_fd;
            if fd > libc::STDERR_FILENO {
                // SAFETY: takes no pointers. A failure means `fd` is not open.
                unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
            }
        }
        Ok(())
    }
}

/// Room for this process's open files, and for many more that other threads may open
/// before the child is made.
fn open_descriptors() -> io::Result<Vec<libc::proc_fdinfo>> {
    // SAFETY: without a buffer, this returns the size of one.
    let size = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDLISTFDS,
            0,
            std::ptr::null_mut(),
            0,
        )
    };
    if size <= 0 {
        return Err(io::Error::last_os_error());
    }
    let empty = libc::proc_fdinfo {
        proc_fd: 0,
        proc_fdtype: 0,
    };
    Ok(vec![
        empty;
        size as usize / size_of::<libc::proc_fdinfo>() + 1024
    ])
}

/// The child's process ID, or `None` if it ended first.
fn read_pid(mut ready: PipeReader) -> Option<u64> {
    let mut pid = [0; 4];
    ready.read_exact(&mut pid).ok()?;
    Some(u32::from_ne_bytes(pid).into())
}
