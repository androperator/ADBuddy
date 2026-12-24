//! The `screenshot` command.

use std::os::fd::AsFd;
use std::path::Path;
use std::time::{Duration, SystemTime};

use adbuddy_core::adb::{self, Adb, Session};
use adbuddy_core::devices::{self, Device, Kind};
use adbuddy_core::host::Host;
use adbuddy_core::media::{self, Frame, Helper, Image, Images, Wishes};
use adbuddy_core::process::{self, Stopped};
use adbuddy_core::screenshot::{self, CaptureError, Screenshot, Target};
use adbuddy_core::screenshot_files::{self, Part};
use adbuddy_core::{Code, Error, Result};
use serde_json::{Value, json};

use crate::args::ScreenshotArgs;
use crate::with_adb;

pub fn run(args: &ScreenshotArgs) -> Result<Value> {
    if let Some(folder) = &args.folder {
        return to_folder(args, folder);
    }
    let target = args
        .output
        .as_deref()
        .map(|path| Target::new(path, args.overwrite))
        .transpose()?;
    with_adb(&args.adb, Duration::from_secs(30), |adb, host, session| {
        let mut device = find(args, adb, host, session)?;
        if device.kind == Kind::DroidSim {
            devices::identify_one(&mut device, adb, session)?;
        }

        // Data that cannot be delivered is kept beside the file it was meant for.
        let keep = |error: Error, bytes: &[u8]| match &target {
            Some(target) if !bytes.is_empty() => match target.save_partial(bytes) {
                Ok(path) => error.with("partialPath", path.to_string_lossy()),
                Err(problem) => error.with("partialError", problem.message),
            },
            _ => error,
        };
        let image = capture(args, adb, &device, host, session)
            .map_err(|failed| keep(failed.error, &failed.partial))?;
        match &target {
            Some(target) => target
                .save(&image.png)
                .map_err(|error| keep(error, &image.png))?,
            None => to_stdout(&image.png, session)?,
        }
        let path = target.as_ref().map(|target| target.path().to_owned());
        let size = (image.width, image.height, image.png.len());
        Ok(data(args, &device, path.as_deref(), size, &image))
    })
}

/// Nothing appears in the folder until every image is ready.
fn to_folder(args: &ScreenshotArgs, folder: &Path) -> Result<Value> {
    with_adb(&args.adb, Duration::from_secs(60), |adb, host, session| {
        let has_wishes = args.frame || args.label || args.half_size;
        let helper = has_wishes.then(|| Helper::locate(host)).transpose()?;
        let mut device = find(args, adb, host, session)?;
        devices::identify_one(&mut device, adb, session)?;
        let time = SystemTime::now();
        let capture = capture(args, adb, &device, host, session).map_err(|failed| failed.error)?;

        let images = match helper {
            None => Images {
                original: whole(&capture),
                output: whole(&capture),
                half: None,
                frame: None,
            },
            Some(helper) => {
                let wishes = Wishes {
                    frame: args.frame.then(|| frame_for(&device, adb)),
                    label: args
                        .label
                        .then(|| label(adb, &device, session))
                        .transpose()?,
                    half_size: args.half_size,
                };
                helper.draw(&capture.png, &wishes, host, session)?
            }
        };
        let framed = if args.frame { "_framed" } else { "" };
        let smaller = format!("{framed}_50");
        let mut parts = Vec::new();
        if args.original {
            parts.push(Part {
                suffix: "",
                png: &images.original.png,
            });
        }
        parts.push(Part {
            suffix: framed,
            png: &images.output.png,
        });
        if let Some(half) = &images.half {
            parts.push(Part {
                suffix: &smaller,
                png: &half.png,
            });
        }
        // From here on it is finished rather than canceled.
        if session.cancel.is_requested() {
            return Err(Error::new(Code::Canceled, "Canceled."));
        }
        let mut paths = screenshot_files::save(folder, &device.name, time, &parts)?.into_iter();
        let text = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
        let original = args.original.then(|| paths.next()).flatten().map(text);
        let output = paths.next();
        let half = paths.next().map(text);

        let Image { png, width, height } = &images.output;
        let mut data = data(
            args,
            &device,
            output.as_deref(),
            (*width, *height, png.len()),
            &capture,
        );
        data["original"] = original.into();
        data["halfSize"] = half.into();
        data["frame"] = images.frame.into();
        Ok(data)
    })
}

fn whole(capture: &Screenshot) -> Image {
    Image {
        png: capture.png.clone(),
        width: capture.width,
        height: capture.height,
    }
}

fn find(args: &ScreenshotArgs, adb: &Adb, host: &Host, session: Session) -> Result<Device> {
    let inherited = host
        .var("ANDROID_SERIAL")
        .map(|serial| serial.to_string_lossy().trim().to_owned());
    let serial = args.device.device.as_deref().or(inherited.as_deref());
    screenshot::find_device(adb, serial, args.device.transport_id.as_deref(), session)
}

fn capture(
    args: &ScreenshotArgs,
    adb: &Adb,
    device: &Device,
    host: &Host,
    session: Session,
) -> std::result::Result<Screenshot, CaptureError> {
    if device.kind != Kind::DroidSim {
        return screenshot::capture(adb, device, args.display.as_deref(), session);
    }
    if args.display.is_some() {
        return Err(CaptureError {
            error: Error::new(Code::UnsupportedDevice, "DroidSim has only one display."),
            partial: Vec::new(),
        });
    }
    screenshot::capture_droidsim(device, host, session)
}

/// Only an emulator has a skin that belongs to it.
pub fn frame_for(device: &Device, adb: &Adb) -> Frame {
    Frame {
        avd: device.avd.as_ref().map(|avd| avd.path.clone()),
        skins: adb.sdk().map(|sdk| sdk.join("skins")),
    }
}

pub fn label(adb: &Adb, device: &Device, session: Session) -> Result<String> {
    let property = |name: &str| {
        let target = adb::target(device.transport_id.as_deref(), &device.serial);
        let value = adb.text(
            &[&target[..], &["shell", "getprop", name]].concat(),
            session,
        )?;
        match value.trim() {
            "" => Err(media::failed(
                "label",
                "The device did not name its Android version.",
            )),
            value => Ok(value.to_owned()),
        }
    };
    let release = property("ro.build.version.release")?;
    let level = property("ro.build.version.sdk")?;
    Ok(format!("Android {release} / API {level}"))
}

fn to_stdout(png: &[u8], session: Session) -> Result<()> {
    let stdout = std::io::stdout();
    process::write_all(stdout.as_fd(), png, session.deadline, Some(session.cancel)).map_err(
        |stopped| match stopped {
            Stopped::Canceled => Error::new(Code::Canceled, "Canceled."),
            Stopped::TimedOut => {
                Error::new(Code::Timeout, "Nothing read the image from stdout in time.")
            }
            Stopped::Failed(error) => Error::new(
                Code::OutputFailed,
                format!("Could not write the image: {error}"),
            ),
        },
    )
}

fn data(
    args: &ScreenshotArgs,
    device: &Device,
    output: Option<&Path>,
    (width, height, bytes): (u32, u32, usize),
    capture: &Screenshot,
) -> Value {
    json!({
        "device": { "serial": device.serial, "kind": device.kind },
        "output": output.map(Path::to_string_lossy),
        "display": args.display,
        "width": width,
        "height": height,
        "bytes": bytes,
        "diagnosticBytes": capture.diagnostic_bytes,
        "original": Value::Null,
        "halfSize": Value::Null,
        "frame": Value::Null,
    })
}
