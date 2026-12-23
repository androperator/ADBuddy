//! Configured AVDs, read from the AVD folder. Needs neither adb nor the emulator.

use std::collections::HashMap;
use std::io::ErrorKind;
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
    pub problem: Option<Problem>,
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
    let unreadable = |error: std::io::Error| {
        Error::new(
            Code::AvdHomeUnreadable,
            format!("Could not read the AVD folder: {error}"),
        )
        .with("avdHome", path.to_string_lossy())
    };
    let entries = match std::fs::read_dir(&path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            result.avd_home.exists = false;
            return Ok(result);
        }
        Err(error) => return Err(unreadable(error)),
    };
    for entry in entries {
        let file = entry.map_err(unreadable)?.path();
        if file.extension().is_some_and(|extension| extension == "ini")
            && let Some(name) = file.file_stem().and_then(|name| name.to_str())
        {
            result.avds.push(read(&path, name));
        }
    }
    result.avds.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(result)
}

fn home(host: &Host) -> Result<(PathBuf, HomeSource)> {
    let folder = |name| host.var(name).map(PathBuf::from);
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
        problem: None,
    };
    let pointer = match read_ini(&home.join(format!("{name}.ini"))) {
        Ok(pointer) => pointer,
        Err(_) => {
            avd.problem = Some(Problem::Unreadable);
            return avd;
        }
    };
    if let Some(path) = pointer.get("path") {
        avd.path = home.join(path);
    }
    // The absolute path goes stale when the folder moves; the relative one does not.
    if !avd.path.is_dir()
        && let Some(relative) = pointer.get("path.rel")
        && let Some(base) = home.parent()
    {
        avd.path = base.join(relative);
    }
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
    let enabled = value("PlayStore.enabled")
        .is_some_and(|value| ["true", "yes"].contains(&value.to_ascii_lowercase().as_str()));
    let includes_store = [value("tag.id"), value("tag.ids"), avd.system_image.clone()]
        .iter()
        .flatten()
        .any(|text| text.contains("playstore"));
    avd.play_store = Some(enabled || includes_store);
    avd
}

fn read_ini(path: &Path) -> std::io::Result<HashMap<String, String>> {
    let bytes = std::fs::read(path)?;
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_owned(), value.trim().to_owned()))
        .collect())
}
