//! A device's version of Android, its language and its screens.

use std::time::{Duration, Instant};

use serde::Serialize;

use crate::adb::{Adb, Session};
use crate::devices::{Device, Kind};
use crate::droidsim;
use crate::host::Host;
use crate::{Code, Error, Result};

/// For each thing that can be missing, so that one that hangs does not cost the others.
const OPTIONAL: Duration = Duration::from_secs(4);

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub android_version: String,
    pub api_level: u32,
    /// Such as `en-AU`.
    pub language: Option<String>,
    pub screen: Option<Screen>,
    /// The largest first. A device with one has only `screen`.
    pub internal_displays: Vec<Display>,
}

/// In pixels, and pixels per inch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    pub width: u32,
    pub height: u32,
    pub density: u32,
    pub physical_width: u32,
    pub physical_height: u32,
    /// Whether somebody changed the size or the density.
    pub is_overridden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Display {
    pub id: String,
    pub width: u32,
    pub height: u32,
    pub density: u32,
}

pub fn read(adb: &Adb, device: &Device, host: &Host, session: Session) -> Result<Details> {
    let property = |name: &str| -> Result<String> {
        let value = adb.ask(device, &format!("getprop {name}"), session)?;
        Ok(value.trim().to_owned())
    };
    let android_version = property("ro.build.version.release")?;
    let api_level = property("ro.build.version.sdk")?.parse();
    let (false, Ok(api_level)) = (android_version.is_empty(), api_level) else {
        let message = format!("{} did not say which Android it has.", device.serial);
        return Err(Error::new(Code::AdbFailed, message));
    };
    let mut details = Details {
        android_version,
        api_level,
        language: None,
        screen: None,
        internal_displays: Vec::new(),
    };
    if device.kind == Kind::DroidSim {
        // adb would tell of a phone there that nobody sees.
        let unit = device.droidsim.as_ref();
        let shown = unit.and_then(|it| droidsim::display(&it.instance, host, briefly(session)));
        details.screen = shown.map(|it| Screen {
            width: it.width,
            height: it.height,
            density: it.density_dpi,
            physical_width: it.width,
            physical_height: it.height,
            is_overridden: false,
        });
        return if session.cancel.is_requested() {
            Err(Error::new(Code::Canceled, "Canceled."))
        } else {
            Ok(details)
        };
    }
    let optional = |command: &str| match adb.ask(device, command, briefly(session)) {
        Ok(text) => Ok(text),
        Err(error) if error.code == Code::Canceled => Err(error),
        Err(_) => Ok(String::new()),
    };
    for name in ["persist.sys.locale", "ro.product.locale"] {
        let language = optional(&format!("getprop {name}"))?;
        if !language.trim().is_empty() {
            details.language = Some(language.trim().into());
            break;
        }
    }
    details.screen = screen(&optional("wm size")?, &optional("wm density")?);
    details.internal_displays = internal_displays(&optional("dumpsys display")?);
    if details.internal_displays.len() == 1 {
        details.internal_displays.clear();
    }
    Ok(details)
}

fn briefly(session: Session) -> Session {
    Session {
        deadline: session.deadline.min(Instant::now() + OPTIONAL),
        ..session
    }
}

/// `Physical size: 1080x2424`, and `Override size:` below it if somebody changed that.
fn screen(size: &str, density: &str) -> Option<Screen> {
    let value = |text: &'_ str, name: &str| {
        let mut lines = text.lines().map(str::trim);
        lines.find_map(|line| Some(line.strip_prefix(name)?.trim().to_owned()))
    };
    let size_of = |name| {
        let text = value(size, name)?;
        let (width, height) = text.split_once('x')?;
        let size: (u32, u32) = (width.parse().ok()?, height.parse().ok()?);
        (size.0 > 1 && size.1 > 1).then_some(size)
    };
    let density_of = |name| {
        let density: u32 = value(density, name)?.parse().ok()?;
        (density > 0).then_some(density)
    };
    let (physical_width, physical_height) = size_of("Physical size:")?;
    let physical_density = density_of("Physical density:")?;
    let other_size = size_of("Override size:");
    let other_density = density_of("Override density:");
    let (width, height) = other_size.unwrap_or((physical_width, physical_height));
    Some(Screen {
        width,
        height,
        density: other_density.unwrap_or(physical_density),
        physical_width,
        physical_height,
        is_overridden: other_size.is_some() || other_density.is_some(),
    })
}

/// Leaves out monitors and displays that exist only in memory.
fn internal_displays(dumpsys: &str) -> Vec<Display> {
    let mut displays: Vec<Display> = Vec::new();
    for line in dumpsys.lines() {
        if let Some(display) = internal_display(line)
            // Each is written several times.
            && !displays.iter().any(|it| it.id == display.id)
        {
            displays.push(display);
        }
    }
    displays.sort_by_key(|it| std::cmp::Reverse(u64::from(it.width) * u64::from(it.height)));
    displays
}

/// `DisplayDeviceInfo{"Screen": uniqueId="local:1", 1080 x 2364, …, density 390, …, type INTERNAL, …}`
fn internal_display(line: &str) -> Option<Display> {
    let info = line.trim().strip_prefix("DisplayDeviceInfo{")?;
    if !info.contains(", type INTERNAL,") {
        return None;
    }
    let (_, info) = info.split_once(": uniqueId=\"")?;
    let (id, info) = info.split_once("\", ")?;
    let (size, info) = info.split_once(',')?;
    let (width, height) = size.split_once(" x ")?;
    let (_, info) = info.split_once(", density ")?;
    let (density, _) = info.split_once(',')?;
    let display = Display {
        id: id.into(),
        width: width.parse().ok()?,
        height: height.parse().ok()?,
        density: density.parse().ok()?,
    };
    (display.width > 1 && display.height > 1 && display.density > 0).then_some(display)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_screen() {
        let plain = Screen {
            width: 1080,
            height: 2424,
            density: 420,
            physical_width: 1080,
            physical_height: 2424,
            is_overridden: false,
        };
        let size = "Physical size: 1080x2424\r\n";
        let density = "Physical density: 420\n";
        assert_eq!(screen(size, density), Some(plain));
        let other = format!("{size}Override size: 720x1616\n");
        let smaller = Screen {
            width: 720,
            height: 1616,
            is_overridden: true,
            ..plain
        };
        assert_eq!(screen(&other, density), Some(smaller));
        let denser = Screen {
            density: 500,
            is_overridden: true,
            ..plain
        };
        let other = format!("{density}Override density: 500\n");
        assert_eq!(screen(size, &other), Some(denser));
        for (size, density) in [
            ("", density),
            (size, ""),
            ("Physical size: 1080", density),
            ("Physical size: 0x0", density),
            ("Physical size: -1x5", density),
            (size, "Physical density: 0"),
            (size, "Physical density: many"),
        ] {
            assert_eq!(screen(size, density), None, "{size} {density}");
        }
    }

    #[test]
    fn reads_the_displays_of_a_foldable() {
        let outer = r#"  DisplayDeviceInfo{"Built-in Screen": uniqueId="local:1", 1080 x 2364, modeId 2, supportedModes [{width=1080, height=2364}], density 390, 390.0 x 390.0 dpi, type INTERNAL, state OFF}"#;
        let inner = r#"  DisplayDeviceInfo{"Built-in Screen": uniqueId="local:0", 2076 x 2152, modeId 1, supportedModes [{width=2076, height=2152}], density 390, 390.0 x 390.0 dpi, type INTERNAL, state ON}"#;
        let monitor = outer
            .replace("INTERNAL", "EXTERNAL")
            .replace("local:1", "local:2");
        let nonsense = "DisplayDeviceInfo{unrecognized, type INTERNAL, }";
        let text = [outer, inner, &monitor, outer, nonsense].join("\n");
        let found = internal_displays(&text);
        let ids: Vec<_> = found.iter().map(|it| (&it.id[..], it.width)).collect();
        assert_eq!(ids, [("local:0", 2076), ("local:1", 1080)]);
        assert_eq!(found[1].density, 390);
    }
}
