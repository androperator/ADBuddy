//! Connected devices, as reported by adb and by the emulators themselves.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::adb::{Adb, Session};
use crate::process::Ending;
use crate::{Code, Error, Result};

/// One emulator that does not answer must not hold up the list for longer than this.
pub(crate) const IDENTITY_LIMIT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    /// Connected and ready.
    Device,
    Unauthorized,
    Authorizing,
    Offline,
    Connecting,
    Bootloader,
    Recovery,
    Rescue,
    Sideload,
    Host,
    Detached,
    NoPermissions,
    Unknown,
}

/// adb's names for every state but "no permissions", which carries an explanation.
const STATES: [(&str, State); 11] = [
    ("device", State::Device),
    ("unauthorized", State::Unauthorized),
    ("authorizing", State::Authorizing),
    ("offline", State::Offline),
    ("connecting", State::Connecting),
    ("bootloader", State::Bootloader),
    ("recovery", State::Recovery),
    ("rescue", State::Rescue),
    ("sideload", State::Sideload),
    ("host", State::Host),
    ("detached", State::Detached),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Physical,
    Emulator,
    DroidSim,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunningAvd {
    pub name: String,
    /// The AVD's content folder, with symbolic links resolved.
    #[serde(serialize_with = "crate::error::path_text")]
    pub path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DroidSim {
    pub instance: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub serial: String,
    pub state: State,
    /// The state in adb's own words.
    pub adb_state: String,
    pub kind: Kind,
    /// The best name for a person: AVD, DroidSim instance or model, else the serial.
    pub name: String,
    pub model: Option<String>,
    pub product: Option<String>,
    /// The device's code name.
    pub device: Option<String>,
    /// Identifies this connection while the adb server keeps running.
    pub transport_id: Option<String>,
    pub avd: Option<RunningAvd>,
    pub droidsim: Option<DroidSim>,
    /// Why an emulator's `avd` or a DroidSim unit's `droidsim` is missing.
    pub identity_error: Option<String>,
}

impl Device {
    pub fn is_ready(&self) -> bool {
        self.state == State::Device
    }
}

/// Lists devices without asking them anything.
pub fn list(adb: &Adb, session: Session) -> Result<Vec<Device>> {
    let reply = adb.text(&["devices", "-l"], session)?;
    parse(&reply).ok_or_else(|| {
        Error::new(Code::AdbFailed, "adb did not return a list of devices.")
            .with("adb", adb.path.to_string_lossy())
    })
}

/// Lists devices and asks each emulator which AVD it runs.
pub fn list_identified(adb: &Adb, session: Session) -> Result<Vec<Device>> {
    let mut devices = list(adb, session)?;
    let unknown = devices.iter_mut().filter(|it| it.kind != Kind::Physical);
    identify_all(unknown, adb, session);
    // An interrupted lookup would otherwise look like an emulator that does not answer.
    if session.cancel.is_requested() {
        return Err(crate::adb::failure(Ending::Canceled, Code::AdbFailed));
    }
    Ok(devices)
}

/// Asks one device what it is. A phone has nothing to add. One that does not answer has an
/// `identity_error`; only the end of the whole operation is a failure.
pub fn identify_one(device: &mut Device, adb: &Adb, session: Session) -> Result<()> {
    if device.kind != Kind::Physical {
        identify(device, adb, session);
    }
    let ending = if session.cancel.is_requested() {
        Ending::Canceled
    } else if Instant::now() >= session.deadline {
        Ending::TimedOut
    } else {
        return Ok(());
    };
    Err(crate::adb::failure(ending, Code::AdbFailed))
}

/// Asks these emulators at the same time what they run.
pub(crate) fn identify_all<'d>(
    devices: impl Iterator<Item = &'d mut Device>,
    adb: &Adb,
    session: Session,
) {
    std::thread::scope(|scope| {
        for device in devices {
            scope.spawn(move || identify(device, adb, session));
        }
    });
}

/// The Mac app marks the instances that it makes. People need not see that.
fn droidsim_name(instance: &str) -> &str {
    instance.strip_prefix("adbuddy-").unwrap_or(instance)
}

fn identify(device: &mut Device, adb: &Adb, session: Session) {
    let session = Session {
        deadline: session.deadline.min(Instant::now() + IDENTITY_LIMIT),
        ..session
    };
    let serial = device.serial.as_str();
    let result = if device.kind == Kind::DroidSim {
        adb.text(
            &["-s", serial, "shell", "getprop", "ro.droidsim.instance"],
            session,
        )
        .map_err(|error| error.message)
        .and_then(|reply| match reply.trim() {
            "" => Err("DroidSim did not name its instance.".into()),
            instance => {
                device.name = droidsim_name(instance).into();
                device.droidsim = Some(DroidSim {
                    instance: instance.into(),
                });
                Ok(())
            }
        })
    } else {
        let ask = |what| {
            adb.text(&["-s", serial, "emu", "avd", what], session)
                .map_err(|error| error.message)
                .and_then(|reply| console_value(&reply))
        };
        ask("name").and_then(|name| {
            let path = PathBuf::from(ask("path")?);
            device.name.clone_from(&name);
            device.avd = Some(RunningAvd {
                name,
                path: path.canonicalize().unwrap_or(path),
            });
            Ok(())
        })
    };
    device.identity_error = result.err();
}

/// The value in an emulator console reply. adb exits with 0 even when the console
/// refuses, so anything but one value followed by `OK` is a failure.
fn console_value(reply: &str) -> std::result::Result<String, String> {
    let lines: Vec<_> = reply
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    match lines[..] {
        [value, "OK"] if value != "NO_AVD_INFO" && !value.starts_with("KO") => Ok(value.into()),
        _ => Err("The emulator did not say which AVD it runs.".into()),
    }
}

/// `None` if there is no list, which is not the same as an empty one.
fn parse(output: &str) -> Option<Vec<Device>> {
    let mut lines = output.lines();
    lines.find(|line| line.trim() == "List of devices attached")?;
    Some(parse_lines(lines))
}

pub(crate) fn parse_lines<'l>(lines: impl Iterator<Item = &'l str>) -> Vec<Device> {
    lines.filter_map(parse_line).collect()
}

/// Reads `SERIAL STATE [usb:…] [key:value …] [transport_id:N]`.
///
/// The serial and state may both contain spaces, so the known parts are found first.
fn parse_line(line: &str) -> Option<Device> {
    let line = line.trim();
    let (line, transport_id) = match line.rsplit_once(" transport_id:") {
        Some((rest, id)) if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) => {
            (rest.trim_end(), Some(id.to_owned()))
        }
        _ => (line, None),
    };
    let (serial, adb_state, state, properties) = split_state(line)?;

    // Values can contain spaces, so each one runs up to the next name adb uses.
    let property = |name: &str| {
        let start = properties.find(&format!(" {name}:"))? + name.len() + 2;
        let value = &properties[start..];
        let end = [" product:", " model:", " device:"]
            .iter()
            .filter_map(|next| value.find(next))
            .min()
            .unwrap_or(value.len());
        Some(value[..end].trim().to_owned()).filter(|value| !value.is_empty())
    };
    let (model, product, device) = (property("model"), property("product"), property("device"));
    let kind = if !serial.starts_with("emulator-") {
        Kind::Physical
    } else if device.as_deref() == Some("droidsim") {
        // DroidSim registers under an emulator serial and names itself here.
        Kind::DroidSim
    } else {
        Kind::Emulator
    };
    let name = match (&model, kind) {
        // An emulator's model describes its system image, not the emulator.
        (Some(model), Kind::Physical) => model.replace('_', " "),
        _ => serial.to_owned(),
    };
    Some(Device {
        serial: serial.into(),
        state,
        adb_state: adb_state.into(),
        kind,
        name,
        model,
        product,
        device,
        transport_id,
        avd: None,
        droidsim: None,
        identity_error: None,
    })
}

/// Splits a line into serial, adb's state text, state and properties.
fn split_state(line: &str) -> Option<(&str, &str, State, &str)> {
    if let Some(at) = line.find(" no permissions") {
        let rest = &line[at + 1..];
        // "no permissions (reason); see [link]", or either part alone.
        let length = [']', ')']
            .into_iter()
            .find_map(|end| rest.rfind(end))
            .map_or("no permissions".len(), |end| end + 1);
        let (state, properties) = rest.split_at(length);
        return Some((line[..at].trim(), state, State::NoPermissions, properties));
    }
    let is_property = |word: &str| word.contains(':');
    let words = line
        .split_whitespace()
        .map(|word| (word.as_ptr() as usize - line.as_ptr() as usize, word));
    for (at, word) in words.skip(1) {
        let properties = &line[at + word.len()..];
        if let Some((_, state)) = STATES.iter().find(|(name, _)| *name == word)
            && properties.split_whitespace().next().is_none_or(is_property)
        {
            return Some((line[..at].trim(), word, *state, properties));
        }
    }
    // A state this version does not know.
    let (serial, rest) = line.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let end = rest
        .split_whitespace()
        .find(|word| is_property(word))
        .map_or(rest.len(), |word| {
            word.as_ptr() as usize - rest.as_ptr() as usize
        });
    let state = rest[..end].trim_end();
    Some((serial, state, State::Unknown, &rest[state.len()..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Device {
        let mut devices = parse(&format!("List of devices attached\n{line}\n\n")).unwrap();
        assert_eq!(devices.len(), 1, "{line}");
        devices.remove(0)
    }

    #[test]
    fn reads_a_phone() {
        let device = one(
            "SERIAL123              device usb:17825792X product:blazer model:Pixel_10_Pro device:blazer transport_id:101",
        );
        assert_eq!(device.serial, "SERIAL123");
        assert_eq!(device.state, State::Device);
        assert_eq!(device.adb_state, "device");
        assert_eq!(device.kind, Kind::Physical);
        assert_eq!(device.name, "Pixel 10 Pro");
        assert_eq!(device.model.as_deref(), Some("Pixel_10_Pro"));
        assert_eq!(device.product.as_deref(), Some("blazer"));
        assert_eq!(device.device.as_deref(), Some("blazer"));
        assert_eq!(device.transport_id.as_deref(), Some("101"));
    }

    #[test]
    fn names_an_unidentified_emulator_by_serial() {
        let device = one(
            "emulator-5554 device product:sdk model:sdk_gphone64_arm64 device:emu64a transport_id:4",
        );
        assert_eq!(device.kind, Kind::Emulator);
        assert_eq!(device.name, "emulator-5554");
    }

    #[test]
    fn recognizes_droidsim() {
        let device = one("emulator-5585 device model:x device:droidsim transport_id:4");
        assert_eq!(device.kind, Kind::DroidSim);
    }

    #[test]
    fn reads_every_state() {
        for (text, state) in STATES {
            let device = one(&format!("SERIAL {text} usb:1-2 transport_id:7"));
            assert_eq!((device.state, device.adb_state.as_str()), (state, text));
            assert_eq!(device.serial, "SERIAL");
            assert_eq!(device.transport_id.as_deref(), Some("7"));
        }
    }

    #[test]
    fn reads_missing_usb_permissions() {
        let full = "no permissions (user in plugdev group; are your udev rules wrong?); see [http://developer.android.com/tools/device.html]";
        for text in [
            full,
            "no permissions (missing udev rules?)",
            "no permissions",
        ] {
            let device = one(&format!("SERIAL {text} usb:1-2 transport_id:7"));
            assert_eq!(device.serial, "SERIAL");
            assert_eq!(device.state, State::NoPermissions);
            assert_eq!(device.adb_state, text);
        }
    }

    #[test]
    fn keeps_serials_with_spaces_and_state_words() {
        let device =
            one("(no serial number)     no permissions (x); see [y] usb:1-2 transport_id:7");
        assert_eq!(device.serial, "(no serial number)");
        let device = one("my device (2)._adb-tls-connect._tcp device product:p transport_id:7");
        assert_eq!(device.serial, "my device (2)._adb-tls-connect._tcp");
        assert_eq!(device.state, State::Device);
    }

    #[test]
    fn keeps_property_values_with_spaces() {
        let device =
            one("S1 device usb:1-1 product:My Tab model:My_Tab device:tab 2 transport_id:1");
        assert_eq!(device.state, State::Device);
        assert_eq!(device.product.as_deref(), Some("My Tab"));
        assert_eq!(device.model.as_deref(), Some("My_Tab"));
        assert_eq!(device.device.as_deref(), Some("tab 2"));
        let device = one("S1 device product: model:M device: transport_id:1");
        assert_eq!((device.product, device.device), (None, None));
    }

    #[test]
    fn keeps_an_unknown_state() {
        let device = one("SERIAL warming up product:p transport_id:7");
        assert_eq!(device.serial, "SERIAL");
        assert_eq!(device.state, State::Unknown);
        assert_eq!(device.adb_state, "warming up");
        assert_eq!(device.product.as_deref(), Some("p"));
    }

    #[test]
    fn ignores_text_before_the_list_and_an_empty_list() {
        let started = "* daemon not running; starting now at tcp:5037\n* daemon started successfully\nList of devices attached\n";
        assert_eq!(parse(started), Some(vec![]));
        assert_eq!(parse(&format!("{started}A\tdevice\n")).unwrap().len(), 1);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn accepts_only_a_complete_console_reply() {
        assert_eq!(console_value("Pixel_9\r\nOK\r\n").as_deref(), Ok("Pixel_9"));
        for reply in [
            "",
            "OK\n",
            "Pixel_9\n",
            "KO: unknown command\n",
            "KO: bad\nOK\n",
            "NO_AVD_INFO\nOK\n",
            "Android Console: Authentication required\nAndroid Console: type 'auth <auth_token>' to authenticate\nOK\n",
        ] {
            assert!(console_value(reply).is_err(), "{reply:?}");
        }
    }
}
