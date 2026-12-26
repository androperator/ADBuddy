//! Configured AVDs, read from the AVD folder. Needs neither adb nor the emulator.

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::host::Host;
use crate::{Code, Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum HomeSource {
    #[serde(rename = "ANDROID_AVD_HOME")]
    AndroidAvdHome,
    #[serde(rename = "ANDROID_USER_HOME")]
    AndroidUserHome,
    #[serde(rename = "standardLocation")]
    StandardLocation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AvdHome {
    #[serde(serialize_with = "crate::error::path_text")]
    pub path: PathBuf,
    pub source: HomeSource,
    pub exists: bool,
}

/// Why an AVD cannot be used as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Problem {
    /// The folder its `.ini` file names is not there.
    MissingFolder,
    /// The folder has no settings in `config.ini`.
    MissingConfig,
    /// Its files are there but cannot be read.
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Avd {
    pub name: String,
    /// The content folder, with symbolic links resolved when it exists. A running
    /// emulator's `avd.path` is the same path. Two AVDs can name one folder.
    #[serde(serialize_with = "crate::error::path_text")]
    pub path: PathBuf,
    /// Text, because previews and minor versions are not whole numbers.
    pub api_level: Option<String>,
    pub abi: Option<String>,
    pub play_store: Option<bool>,
    pub device_profile: Option<String>,
    /// The SDK package of the system image.
    pub system_image: Option<String>,
    /// The size of its screen, as it was set up.
    pub screen: Option<Screen>,
    pub problem: Option<Problem>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    pub width: u32,
    pub height: u32,
    pub density_dpi: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AvdList {
    pub avd_home: AvdHome,
    pub avds: Vec<Avd>,
}

/// Lists AVDs by name. Broken ones are included and say what is wrong.
pub fn list(host: &Host) -> Result<AvdList> {
    let (path, source) = home(host)?;
    let mut result = AvdList {
        avd_home: AvdHome {
            path: path.clone(),
            source,
            exists: true,
        },
        avds: Vec::new(),
    };
    match names_in(&path)? {
        Some(names) => result.avds = names.iter().map(|name| read(&path, name)).collect(),
        None => result.avd_home.exists = false,
    }
    Ok(result)
}

/// The AVDs of one AVD home, by name.
pub fn list_in(home: &Path) -> Result<Vec<Avd>> {
    let names = names_in(home)?.unwrap_or_default();
    Ok(names.iter().map(|name| read(home, name)).collect())
}

/// How `name` is spelled in the AVD home, if anything there has it. Most Macs take small
/// and capital letters for the same.
pub fn spelled(home: &Path, name: &str) -> Result<Option<String>> {
    let names = names_in(home)?.unwrap_or_default();
    let exact = names.iter().find(|it| *it == name);
    Ok(exact.cloned().or_else(|| {
        let file = home.join(format!("{name}.ini"));
        file.symlink_metadata().ok()?;
        let mut names = names.into_iter();
        names.find(|it| it.to_lowercase() == name.to_lowercase())
    }))
}

/// `None` if there is no such folder.
fn names_in(home: &Path) -> Result<Option<Vec<String>>> {
    let unreadable = |error: std::io::Error| {
        Error::new(
            Code::AvdHomeUnreadable,
            format!("Could not read the AVD folder: {error}"),
        )
        .with("avdHome", home.to_string_lossy())
    };
    let entries = match std::fs::read_dir(home) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
    };
    let mut names = Vec::new();
    for entry in entries {
        let file = entry.map_err(unreadable)?.path();
        if file.extension().is_some_and(|extension| extension == "ini")
            && let Some(name) = file.file_stem().and_then(|name| name.to_str())
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(Some(names))
}

pub(crate) fn home(host: &Host) -> Result<(PathBuf, HomeSource)> {
    // An AVD's `.ini` file has to name its folder from the root.
    let folder = |name| {
        let path = PathBuf::from(host.var(name)?);
        Some(std::path::absolute(&path).unwrap_or(path))
    };
    if let Some(path) = folder("ANDROID_AVD_HOME") {
        Ok((path, HomeSource::AndroidAvdHome))
    } else if let Some(path) = folder("ANDROID_USER_HOME") {
        Ok((path.join("avd"), HomeSource::AndroidUserHome))
    } else if let Some(path) = &host.home {
        Ok((path.join(".android/avd"), HomeSource::StandardLocation))
    } else {
        Err(Error::new(
            Code::AvdHomeUnreadable,
            "There is no home folder to look for AVDs in.",
        ))
    }
}

fn read(home: &Path, name: &str) -> Avd {
    let mut avd = Avd {
        name: name.into(),
        path: home.join(format!("{name}.avd")),
        api_level: None,
        abi: None,
        play_store: None,
        device_profile: None,
        system_image: None,
        screen: None,
        problem: None,
    };
    let pointer = match read_ini(&home.join(format!("{name}.ini"))) {
        Ok(pointer) => pointer,
        Err(_) => {
            avd.problem = Some(Problem::Unreadable);
            return avd;
        }
    };
    avd.path = content_folder(home, name, &pointer, |path| {
        Ok::<_, std::convert::Infallible>(path.is_dir())
    })
    .unwrap();
    let folder = match avd.path.canonicalize() {
        Ok(folder) => folder,
        Err(error) => {
            avd.problem = Some(if error.kind() == ErrorKind::NotFound {
                Problem::MissingFolder
            } else {
                Problem::Unreadable
            });
            return avd;
        }
    };
    let config = match read_ini(&folder.join("config.ini")) {
        Ok(config) => config,
        Err(error) if error.kind() == ErrorKind::NotFound => HashMap::new(),
        Err(_) => {
            avd.path = folder;
            avd.problem = Some(Problem::Unreadable);
            return avd;
        }
    };
    avd.path = folder;
    if config.is_empty() {
        avd.problem = Some(Problem::MissingConfig);
        return avd;
    }

    let value = |key: &str| config.get(key).filter(|value| !value.is_empty()).cloned();
    // The setting can start with the SDK's folder. The package is the part after that.
    avd.system_image = value("image.sysdir.1").and_then(|folder| {
        let parts: Vec<_> = folder.split('/').filter(|part| !part.is_empty()).collect();
        let start = parts.iter().rposition(|part| *part == "system-images")?;
        Some(parts[start..].join(";"))
    });
    avd.api_level = avd
        .system_image
        .as_deref()
        .and_then(|image| image.split(';').nth(1)?.strip_prefix("android-"))
        .or_else(|| pointer.get("target")?.strip_prefix("android-"))
        // An extension level, as in `android-35-ext15`, is not part of the API level.
        .map(|level| level.split("-ext").next().unwrap_or(level).to_owned());
    avd.abi = value("abi.type");
    avd.device_profile = value("hw.device.name");
    let number = |key| value(key)?.parse().ok().filter(|number| *number > 0);
    avd.screen = (|| {
        Some(Screen {
            width: number("hw.lcd.width")?,
            height: number("hw.lcd.height")?,
            density_dpi: number("hw.lcd.density")?,
        })
    })();
    let enabled = value("PlayStore.enabled")
        .is_some_and(|value| ["true", "yes"].contains(&value.to_ascii_lowercase().as_str()));
    let includes_store = [value("tag.id"), value("tag.ids"), avd.system_image.clone()]
        .iter()
        .flatten()
        .any(|text| text.contains("playstore"));
    avd.play_store = Some(enabled || includes_store);
    avd
}

/// The room that a folder takes on the disk, or `None` if some of it cannot be read.
pub fn disk_bytes(folder: &Path) -> Option<u64> {
    let mut bytes = 0;
    let mut folders = vec![folder.to_owned()];
    // A file with several names is there only once.
    let mut counted = HashSet::new();
    while let Some(next) = folders.pop() {
        let entries = match std::fs::read_dir(&next) {
            Ok(entries) => entries,
            // A running emulator removes folders.
            Err(error) if error.kind() == ErrorKind::NotFound && next != folder => continue,
            Err(_) => return None,
        };
        for entry in entries {
            let entry = entry.ok()?;
            let data = match entry.metadata() {
                Ok(data) => data,
                // And files.
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(_) => return None,
            };
            if data.is_dir() {
                folders.push(entry.path());
            }
            if data.nlink() == 1 || data.is_dir() || counted.insert((data.dev(), data.ino())) {
                bytes += data.blocks() * 512;
            }
        }
    }
    Some(bytes)
}

/// Both discovery and lease checks must interpret pointers from the same base.
/// The lease engine propagates errors that a listing can tolerate.
pub fn content_folder<E>(
    home: &Path,
    name: &str,
    pointer: &HashMap<String, String>,
    is_folder: impl FnOnce(&Path) -> std::result::Result<bool, E>,
) -> std::result::Result<PathBuf, E> {
    let value = |key: &str| pointer.get(key).filter(|value| !value.is_empty());
    let folder =
        value("path").map_or_else(|| home.join(format!("{name}.avd")), |path| home.join(path));
    if let (Some(relative), Some(parent)) = (value("path.rel"), home.parent())
        && !is_folder(&folder)?
    {
        return Ok(parent.join(relative));
    }
    Ok(folder)
}

pub(crate) fn read_ini(path: &Path) -> std::io::Result<HashMap<String, String>> {
    Ok(parse_ini(&std::fs::read(path)?))
}

/// Android pointer and configuration files can start with a byte order mark.
pub fn parse_ini(bytes: &[u8]) -> HashMap<String, String> {
    let trim = |s: &str| {
        s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .to_owned()
    };
    String::from_utf8_lossy(bytes)
        .lines()
        .map(trim)
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let (key, value) = line.split_once('=')?;
            (!key.is_empty()).then(|| (trim(key), trim(value)))
        })
        .collect()
}
