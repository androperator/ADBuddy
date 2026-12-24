//! Plain screenshots: exactly the image the device made, or an error.

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use crate::adb::{self, Adb, Session};
use crate::devices::{self, Device};
use crate::host::Host;
use crate::process::{self, Ending, Limits, Output};
use crate::{Code, Error, Result};

const IMAGE_LIMIT: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Screenshot {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// How much the device wrote besides the image. The text itself may be private.
    pub diagnostic_bytes: u64,
}

/// A failed capture and any image data received before it failed.
#[derive(Debug)]
pub struct CaptureError {
    pub error: Error,
    pub partial: Vec<u8>,
}

/// Picks the device named by `serial`, else the only one that is ready.
pub fn choose_device(devices: Vec<Device>, serial: Option<&str>) -> Result<Device> {
    let device = if let Some(serial) = serial {
        let connected = serials(&devices);
        let mut named: Vec<_> = devices
            .into_iter()
            .filter(|device| device.serial == serial)
            .collect();
        match named.len() {
            1 => named.remove(0),
            0 => {
                return Err(Error::new(
                    Code::DeviceNotFound,
                    format!("{serial} is not connected."),
                )
                .with("connected", connected));
            }
            // Some makers give every phone the same serial.
            _ => {
                let ids: Vec<_> = named
                    .iter()
                    .map(|device| json!(device.transport_id))
                    .collect();
                return Err(Error::new(
                    Code::DeviceAmbiguous,
                    format!("More than one connected device has the serial {serial}."),
                )
                .with("transportIds", ids));
            }
        }
    } else {
        let connected = serials(&devices);
        let mut ready: Vec<_> = devices.into_iter().filter(Device::is_ready).collect();
        match ready.len() {
            1 => ready.remove(0),
            0 => {
                return Err(
                    Error::new(Code::NoDevice, "No device is ready.").with("connected", connected)
                );
            }
            _ => {
                return Err(
                    Error::new(Code::DeviceAmbiguous, "More than one device is ready.")
                        .with("ready", serials(&ready)),
                );
            }
        }
    };
    if !device.is_ready() {
        return Err(Error::new(
            Code::DeviceNotReady,
            format!("{} is not ready: {}.", device.serial, device.adb_state),
        )
        .with("device", device.serial)
        .with(
            "state",
            serde_json::to_value(device.state).unwrap_or_default(),
        ));
    }
    Ok(device)
}

fn serials(devices: &[Device]) -> Vec<Value> {
    devices
        .iter()
        .map(|device| device.serial.clone().into())
        .collect()
}

/// Lists devices and picks one. See [`choose_device`].
pub fn find_device(adb: &Adb, serial: Option<&str>, session: Session) -> Result<Device> {
    choose_device(devices::list(adb, session)?, serial)
}

/// Captures one screen of a phone or an emulator. `display` is a physical display ID; without
/// it the device chooses.
pub fn capture(
    adb: &Adb,
    device: &Device,
    display: Option<&str>,
    session: Session,
) -> std::result::Result<Screenshot, CaptureError> {
    let refuse = |error| CaptureError {
        error,
        partial: Vec::new(),
    };
    // The connection's own number, so an emulator that has since taken over this serial
    // cannot be captured by mistake.
    let args = adb::target(device.transport_id.as_deref(), &device.serial);
    let mut screencap = vec!["screencap", "-p"];
    if let Some(display) = display {
        screencap.extend(["-d", display]);
    }
    let run = |how: &[&str]| {
        let args = [&args[..], how, &screencap[..]].concat();
        adb.run(&args, IMAGE_LIMIT, session).map_err(refuse)
    };
    // Without a terminal, the device keeps its messages apart from the image.
    let mut output = run(&["shell", "-T"])?;
    if is_too_old(&output) {
        output = run(&["exec-out"])?;
    }
    check(output, |output| capture_failure(output, device))
}

/// Android 6 and earlier can only mix messages into the image, which is then refused.
fn is_too_old(output: &Output) -> bool {
    let said = String::from_utf8_lossy(&output.stderr);
    // The second is how older versions of adb say it.
    let refusals = ["only supports allocating a pty", "doesn't support PTY args"];
    matches!(output.ending, Ending::Exited(status) if status != 0)
        && output.stdout.is_empty()
        && refusals.iter().any(|refusal| said.contains(refusal))
}

/// Captures the window of a DroidSim unit, which adb cannot do.
pub fn capture_droidsim(
    device: &Device,
    host: &Host,
    session: Session,
) -> std::result::Result<Screenshot, CaptureError> {
    let refuse = |error| CaptureError {
        error,
        partial: Vec::new(),
    };
    let Some(droidsim) = &device.droidsim else {
        let error = Error::new(
            Code::DeviceNotReady,
            format!("{} did not say which DroidSim unit it is.", device.serial),
        );
        return Err(refuse(error));
    };
    let Some(program) = droidsim_program(host) else {
        let error = Error::new(Code::UnsupportedDevice, "DroidSim is not set up here.");
        return Err(refuse(error));
    };
    let mut command = Command::new(&program);
    command
        .args(["apksim", "--", "screenshot", "--instance"])
        .args([&droidsim.instance, "-"])
        .env("ANDROID_CLI_APKSIM", "1");
    let limits = Limits {
        deadline: session.deadline,
        stdout: IMAGE_LIMIT,
        cancel: session.cancel,
    };
    let output = process::run(&mut command, limits).map_err(|error| {
        let message = format!("Could not run DroidSim: {error}");
        refuse(Error::new(Code::CaptureFailed, message))
    })?;
    check(output, |output| match output.ending {
        // It says so with this status.
        Ending::Exited(3) => Error::new(
            Code::DeviceNotReady,
            "No app is running in this DroidSim window.",
        ),
        Ending::Canceled => adb::failure(output.ending, Code::CaptureFailed),
        Ending::TimedOut => Error::new(Code::Timeout, "DroidSim did not finish in time."),
        ending => {
            let message = droidsim_message(&output.stderr)
                .unwrap_or_else(|| "DroidSim could not capture the window.".into());
            let error = Error::new(Code::CaptureFailed, message);
            match ending {
                Ending::Exited(status) => error.with("exitCode", status),
                _ => error,
            }
        }
    })
}

/// What DroidSim itself said. Other lines are from the app that runs in it, and can be private.
fn droidsim_message(stderr: &[u8]) -> Option<String> {
    let starts = ["droidsim: ", "droidsim adbd: ", "droidsim ctl: "];
    String::from_utf8_lossy(stderr)
        .lines()
        .find_map(|line| starts.iter().find_map(|start| line.strip_prefix(start)))
        .map(str::to_owned)
}

/// Without a pack that is there already, `android-cli` could start to download one.
fn droidsim_program(host: &Host) -> Option<PathBuf> {
    let android = host.home.as_ref()?.join(".android");
    let program = android.join("bin/android-cli");
    let has_pack = fs::read_dir(android.join("cli/packs"))
        .ok()?
        .filter_map(std::result::Result::ok)
        .any(|pack| adb::is_program(&pack.path().join("apksim/bin/apksim")));
    (has_pack && adb::is_program(&program)).then_some(program)
}

fn check(
    output: Output,
    failure: impl Fn(&Output) -> Error,
) -> std::result::Result<Screenshot, CaptureError> {
    let error = if output.succeeded() {
        match png_size(&output.stdout) {
            Ok((width, height)) => {
                return Ok(Screenshot {
                    png: output.stdout,
                    width,
                    height,
                    diagnostic_bytes: output.stderr_bytes,
                });
            }
            Err(problem) => Error::new(
                Code::InvalidImage,
                format!("The device did not return a valid image: {problem}."),
            ),
        }
    } else {
        failure(&output)
    };
    Err(CaptureError {
        error: error
            .with("receivedBytes", output.stdout.len())
            .with("diagnosticBytes", output.stderr_bytes),
        partial: output.stdout,
    })
}

/// Explains a failed capture without repeating text the device wrote.
fn capture_failure(output: &Output, device: &Device) -> Error {
    let said = String::from_utf8_lossy(&output.stderr);
    if matches!(output.ending, Ending::Exited(_)) && output.stdout.is_empty() {
        let gone = [
            "error: no device with transport id",
            "error: device '",
            "error: device offline",
        ];
        if gone
            .iter()
            .any(|start| said.trim_start().starts_with(start))
        {
            return Error::new(
                Code::DeviceNotReady,
                format!("{} disconnected before the capture.", device.serial),
            );
        }
    }
    adb::failure(output.ending, Code::CaptureFailed)
}

/// Checks that `bytes` is one complete PNG and nothing else, and returns its size.
pub fn png_size(bytes: &[u8]) -> std::result::Result<(u32, u32), &'static str> {
    let mut rest = bytes
        .strip_prefix(b"\x89PNG\r\n\x1a\n")
        .ok_or("it is not a PNG")?;
    let mut size = None;
    loop {
        let (length, after) = rest.split_first_chunk::<4>().ok_or("it is incomplete")?;
        let (name, after) = after.split_first_chunk::<4>().ok_or("it is incomplete")?;
        let length = u32::from_be_bytes(*length) as usize;
        // Every chunk's data is followed by a four-byte checksum.
        if after.len() < length + 4 {
            return Err("it is incomplete");
        }
        let (data, after) = after.split_at(length);
        rest = &after[4..];
        match (name, size) {
            (b"IHDR", None) if length == 13 => {
                let number = |at: usize| {
                    u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
                };
                let (width, height) = (number(0), number(4));
                if width == 0 || height == 0 {
                    return Err("it has no size");
                }
                size = Some((width, height));
            }
            (_, None) => return Err("it is not a PNG"),
            (b"IEND", Some(size)) if rest.is_empty() => return Ok(size),
            (b"IEND", _) => return Err("there is other data after it"),
            _ => {}
        }
    }
}

/// A file about to be written. Checking it first avoids capturing for nothing.
#[derive(Debug)]
pub struct Target {
    path: PathBuf,
    folder: PathBuf,
    overwrite: bool,
}

impl Target {
    pub fn new(path: &Path, overwrite: bool) -> Result<Self> {
        let names_folder = path.as_os_str().as_bytes().ends_with(b"/");
        let path = std::path::absolute(path).map_err(|error| output_error(path, &error))?;
        let folder = match (path.parent(), path.file_name()) {
            (Some(folder), Some(_)) if folder.is_dir() => folder.to_owned(),
            _ => {
                return Err(Error::new(
                    Code::OutputFailed,
                    format!("There is no folder to save {} in.", path.display()),
                )
                .with("output", path.to_string_lossy()));
            }
        };
        if names_folder || path.is_dir() {
            return Err(Error::new(
                Code::OutputFailed,
                format!("{} is a folder.", path.display()),
            )
            .with("output", path.to_string_lossy()));
        }
        let target = Self {
            path,
            folder,
            overwrite,
        };
        if !overwrite && target.path.symlink_metadata().is_ok() {
            return Err(target.exists());
        }
        Ok(target)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Puts the finished file in place in one step, so it is never seen half-written.
    pub fn save(&self, bytes: &[u8]) -> Result<()> {
        let (temporary, file) = self
            .create("tmp", 0o666)
            .map_err(|error| output_error(&self.path, &error))?;
        let result = write(file, bytes)
            .map_err(|error| output_error(&self.path, &error))
            .and_then(|()| self.publish(&temporary));
        // Already gone if it was renamed into place.
        let _ = fs::remove_file(&temporary);
        result
    }

    /// Keeps incomplete data for inspection, readable only by this user.
    pub fn save_partial(&self, bytes: &[u8]) -> Result<PathBuf> {
        let (path, file) = self
            .create("partial", 0o600)
            .map_err(|error| output_error(&self.path, &error))?;
        write(file, bytes).map_err(|error| {
            let _ = fs::remove_file(&path);
            output_error(&path, &error)
        })?;
        Ok(path)
    }

    fn publish(&self, temporary: &Path) -> Result<()> {
        let failed = |error| output_error(&self.path, &error);
        if self.overwrite {
            return fs::rename(temporary, &self.path).map_err(failed);
        }
        // Unlike a rename, a link never replaces an existing file.
        match fs::hard_link(temporary, &self.path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => return Err(self.exists()),
            Err(_) => {}
        }
        // Some disks have no links. Claim the name first, then replace our own claim.
        match File::create_new(&self.path) {
            Ok(_) => fs::rename(temporary, &self.path).map_err(|error| {
                let _ = fs::remove_file(&self.path);
                failed(error)
            }),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => Err(self.exists()),
            Err(error) => Err(failed(error)),
        }
    }

    fn create(&self, extension: &str, mode: u32) -> std::io::Result<(PathBuf, File)> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        loop {
            let path = self.folder.join(format!(
                ".adbuddy-{}-{}.{extension}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&path)
            {
                Ok(file) => return Ok((path, file)),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }

    fn exists(&self) -> Error {
        Error::new(
            Code::OutputExists,
            format!("{} already exists.", self.path.display()),
        )
        .with("output", self.path.to_string_lossy())
    }
}

fn write(mut file: File, bytes: &[u8]) -> std::io::Result<()> {
    file.write_all(bytes)
}

fn output_error(path: &Path, error: &std::io::Error) -> Error {
    Error::new(
        Code::OutputFailed,
        format!("Could not save {}: {error}", path.display()),
    )
    .with("output", path.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut bytes = (data.len() as u32).to_be_bytes().to_vec();
        bytes.extend(name);
        bytes.extend(data);
        bytes.extend([0; 4]);
        bytes
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut header = [width.to_be_bytes(), height.to_be_bytes()].concat();
        header.extend([8, 6, 0, 0, 0]);
        [
            b"\x89PNG\r\n\x1a\n".to_vec(),
            chunk(b"IHDR", &header),
            chunk(b"IDAT", &[1, 2, 3]),
            chunk(b"IEND", &[]),
        ]
        .concat()
    }

    #[test]
    fn accepts_only_one_complete_png() {
        let good = png(1080, 2400);
        assert_eq!(png_size(&good), Ok((1080, 2400)));
        for length in 0..good.len() {
            assert!(png_size(&good[..length]).is_err(), "{length} bytes");
        }
        assert!(png_size(&[&good[..], b"x"].concat()).is_err());
        assert!(png_size(&[b"x", &good[..]].concat()).is_err());
        assert!(png_size(&png(0, 5)).is_err());
        assert!(png_size(&[&good[..8], &chunk(b"IEND", &[])[..]].concat()).is_err());
        let huge = [&good[..8], &u32::MAX.to_be_bytes(), b"IHDR"].concat();
        assert!(png_size(&huge).is_err());
    }
}
