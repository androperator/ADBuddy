//! Finds AVDs the way the emulator does, for deciding who may use them.
//!
//! Every tool that shares the lease files has to come to the same folder, letter for
//! letter. A file that is there but cannot be read is an error: it may be a second name for
//! an AVD that is in use.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use adbuddy_core::host::{Host, account_home};
use serde::Serialize;

use crate::records::{SdkOperation, name_key};
use crate::world::Answer;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Form {
    Phone,
    Fold,
    Tablet,
    Wear,
    Tv,
    Auto,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Avd {
    pub name: String,
    /// Its folder with symbolic links resolved. Several names can share one folder, and
    /// so one emulator.
    pub path: String,
    pub api: Option<u32>,
    pub form: Form,
    pub play_store: bool,
}

pub(crate) fn find<'a>(avds: &'a [Avd], name: &str) -> Option<&'a Avd> {
    avds.iter()
        .find(|avd| name_key(&avd.name) == name_key(name))
}

/// The folder with the `.ini` files, with symbolic links resolved.
pub fn home(host: &Host) -> Option<PathBuf> {
    let named = |name: &str| {
        let value = host.var(name)?.to_string_lossy().trim().to_owned();
        Some(PathBuf::from(value))
    };
    let home = named("ANDROID_AVD_HOME")
        .or_else(|| Some(named("ANDROID_USER_HOME")?.join("avd")))
        .or_else(|| Some(account_home()?.join(".android/avd")))?;
    let home = std::path::absolute(&home).unwrap_or(home);
    Some(fs::canonicalize(&home).unwrap_or(home))
}

pub fn discover(home: &Path) -> Answer<Vec<Avd>> {
    let Some(entries) = present(fs::read_dir(home), home)? else {
        return Ok(Vec::new());
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| cannot_read(home, &error))?;
        if let Some(name) = entry.file_name().to_string_lossy().strip_suffix(".ini") {
            names.push(name.to_owned());
        }
    }
    names.sort();

    let mut avds = Vec::new();
    for name in names {
        let pointer = read_ini(&home.join(format!("{name}.ini")))?.unwrap_or_default();
        let folder = content_folder(home, &name, &pointer)?;
        let config = read_ini(&folder.join("config.ini"))?.unwrap_or_default();
        if config.is_empty() {
            continue;
        }
        let Some(path) = present(fs::canonicalize(&folder), &folder)? else {
            continue;
        };
        let value = |key: &str| config.get(key).map_or("", String::as_str);
        let image = value("image.sysdir.1");
        let target = pointer.get("target").map_or("", String::as_str);
        avds.push(Avd {
            name,
            path: path.to_string_lossy().into_owned(),
            api: api_level(image).or_else(|| api_level(target)),
            form: form(value("hw.device.name"), image),
            play_store: value("PlayStore.enabled") == "true"
                || value("tag.ids").contains("playstore")
                || value("tag.id").contains("playstore"),
        });
    }
    Ok(avds)
}

/// Whether an SDK command that has ended left the AVD's `.ini` and folder both there or
/// both gone, and readable unless they were to be deleted.
pub fn sdk_files_consistent(
    home: &Path,
    operation: SdkOperation,
    name: &str,
    recorded: &Path,
) -> Answer<bool> {
    let pointer = read_ini(&home.join(format!("{name}.ini")))?;
    let has_pointer = pointer.is_some();
    let pointer = pointer.unwrap_or_default();
    let folder = content_folder(home, name, &pointer)?;
    // Without the .ini nothing points at the folder, but the record says which it was.
    let has_folder = is_folder(&folder)? || (!has_pointer && is_folder(recorded)?);
    if has_pointer != has_folder {
        return Ok(false);
    }
    if operation == SdkOperation::Delete || !has_pointer {
        return Ok(true);
    }
    let config = read_ini(&folder.join("config.ini"))?.unwrap_or_default();
    Ok(!pointer.is_empty() && !config.is_empty())
}

fn content_folder(home: &Path, name: &str, pointer: &HashMap<String, String>) -> Answer<PathBuf> {
    let value = |key: &str| pointer.get(key).filter(|value| !value.is_empty());
    let folder = match value("path") {
        Some(path) => PathBuf::from(path),
        None => home.join(format!("{name}.avd")),
    };
    Ok(match (value("path.rel"), home.parent()) {
        (Some(relative), Some(parent)) if !is_folder(&folder)? => parent.join(relative),
        _ => folder,
    })
}

/// `None` if there is no such file.
fn read_ini(path: &Path) -> Answer<Option<HashMap<String, String>>> {
    let Some(text) = present(fs::read(path), path)? else {
        return Ok(None);
    };
    // Some editors put a byte order mark first.
    let trim = |text: &str| {
        text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .to_owned()
    };
    Ok(Some(
        String::from_utf8_lossy(&text)
            .split('\n')
            .map(trim)
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let (key, value) = line.split_once('=')?;
                (!key.is_empty()).then(|| (trim(key), trim(value)))
            })
            .collect(),
    ))
}

fn is_folder(path: &Path) -> Answer<bool> {
    Ok(present(fs::metadata(path), path)?.is_some_and(|data| data.is_dir()))
}

/// `None` if nothing usable is there, which only these errors mean.
fn present<T>(result: io::Result<T>, path: &Path) -> Answer<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(libc::ENOENT | libc::ENOTDIR | libc::EISDIR | libc::ELOOP)
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(cannot_read(path, &error)),
    }
}

fn cannot_read(path: &Path, error: &io::Error) -> String {
    format!("Cannot read {}: {error}", path.display())
}

/// The number after the first `android-` that has one.
fn api_level(text: &str) -> Option<u32> {
    text.split("android-").skip(1).find_map(|rest| {
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse().ok()
    })
}

fn form(device: &str, image: &str) -> Form {
    let text = format!("{device} {image}").to_lowercase();
    let words: HashSet<&str> = text
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .collect();
    let has = |part: &str| text.contains(part);
    if has("wear") {
        Form::Wear
    } else if words.contains("tv") || has("android-tv") || has("google-tv") {
        Form::Tv
    } else if has("automotive") {
        Form::Auto
    } else if has("fold") || has("flip") {
        Form::Fold
    } else if has("tablet")
        || ["nexus_7", "nexus_9", "nexus_10"]
            .iter()
            .any(|word| words.contains(word))
    {
        Form::Tablet
    } else {
        Form::Phone
    }
}
