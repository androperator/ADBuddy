//! How captures are made if nobody says otherwise. The Mac app shows these, and agents that use
//! the MCP server get them.

use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::host::Host;
use crate::{Code, Error, Result};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Where captures are saved. Without one it is `Screenshots` in the home folder.
    pub folder: Option<PathBuf>,
    pub screenshot: Screenshot,
    pub recording: Recording,
    /// Settings of a newer version, which are kept.
    #[serde(flatten)]
    pub others: Map<String, Value>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Screenshot {
    pub frame: bool,
    pub keep_original: bool,
    pub half_size: bool,
    /// Also for framed recordings.
    pub label: bool,
    #[serde(flatten)]
    pub others: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Recording {
    /// Megabits per second.
    pub bit_rate: u32,
    /// Percent of the screen's own size.
    pub scale: u32,
    pub show_taps: bool,
    pub frame: bool,
    #[serde(flatten)]
    pub others: Map<String, Value>,
}

impl Default for Recording {
    fn default() -> Self {
        Self {
            bit_rate: 8,
            scale: 100,
            show_taps: false,
            frame: false,
            others: Map::new(),
        }
    }
}

/// The file with the settings, which need not be there.
#[derive(Clone, Debug)]
pub struct Store {
    pub file: PathBuf,
}

impl Store {
    pub fn new(host: &Host) -> Result<Self> {
        let home = host.home.as_deref();
        let folder = if cfg!(target_os = "macos") {
            home.map(|home| home.join("Library/Application Support/ADBuddy"))
        } else {
            let named = host.var("XDG_CONFIG_HOME").map(PathBuf::from);
            // Others are to be ignored, says the standard.
            let named = named.filter(|named| named.is_absolute());
            named
                .or_else(|| home.map(|home| home.join(".config")))
                .map(|folder| folder.join("adbuddy"))
        };
        let folder = folder
            .ok_or_else(|| Error::new(Code::SettingsUnreadable, "There is no home folder."))?;
        Ok(Self {
            file: folder.join("settings.json"),
        })
    }

    /// `None` if nothing was ever changed.
    pub fn read(&self) -> Result<Option<Settings>> {
        let unreadable = |problem: String| {
            let message = format!("The settings in {} {problem}", self.file.display());
            Error::new(Code::SettingsUnreadable, message).with("file", self.file.to_string_lossy())
        };
        let text = match std::fs::read(&self.file) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(unreadable(format!("cannot be read: {error}"))),
        };
        let settings: Settings = serde_json::from_slice(&text)
            .map_err(|error| unreadable(format!("make no sense: {error}")))?;
        settings
            .check()
            .map_err(|problem| unreadable(format!("make no sense: {problem}")))?;
        Ok(Some(settings))
    }

    /// Changes the settings, and leaves alone what others change at the same moment.
    pub fn change(&self, change: impl FnOnce(&mut Settings)) -> Result<Settings> {
        let failed = |error: std::io::Error| {
            let message = format!("{} cannot be written: {error}", self.file.display());
            Error::new(Code::SettingsNotSaved, message).with("file", self.file.to_string_lossy())
        };
        let folder = self.file.parent().unwrap_or(Path::new("/"));
        std::fs::create_dir_all(folder).map_err(failed)?;
        // Held until the end, and only for a moment by anybody.
        let turn = File::open(folder).map_err(failed)?;
        turn.lock().map_err(failed)?;
        let mut settings = self.read()?.unwrap_or_default();
        change(&mut settings);
        let mut text = serde_json::to_vec_pretty(&settings).map_err(|it| failed(it.into()))?;
        text.push(b'\n');
        // Whoever reads it meanwhile gets the old ones or the new ones.
        let new = folder.join(format!(".settings.{}.json", std::process::id()));
        let written = File::create(&new)
            .and_then(|mut file| file.write_all(&text).and_then(|()| file.sync_all()))
            .and_then(|()| std::fs::rename(&new, &self.file));
        if let Err(error) = written {
            let _ = std::fs::remove_file(&new);
            return Err(failed(error));
        }
        Ok(settings)
    }
}

impl Settings {
    fn check(&self) -> std::result::Result<(), String> {
        if self.folder.as_ref().is_some_and(|it| !it.is_absolute()) {
            return Err("folder has to be a whole path".into());
        }
        if !(1..=200).contains(&self.recording.bit_rate) {
            return Err("bitRate has to be from 1 to 200".into());
        }
        if ![100, 75, 50, 25].contains(&self.recording.scale) {
            return Err("scale has to be 100, 75, 50 or 25".into());
        }
        Ok(())
    }

    pub fn folder(&self, host: &Host) -> Result<PathBuf> {
        let usual = || host.home.as_ref().map(|home| home.join("Screenshots"));
        self.folder
            .clone()
            .or_else(usual)
            .ok_or_else(|| Error::new(Code::OutputFailed, "There is no home folder."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("new/ADBuddy/settings.json");
        (home, Store { file })
    }

    #[test]
    fn keeps_what_is_changed() {
        let (_home, store) = store();
        assert_eq!(store.read().unwrap(), None);
        assert!(!store.file.parent().unwrap().exists());
        store
            .change(|it| it.folder = Some("/shots".into()))
            .unwrap();
        let settings = store.change(|it| it.recording.scale = 50).unwrap();
        assert_eq!(settings.folder, Some("/shots".into()));
        assert_eq!(settings.recording.bit_rate, 8);
        assert_eq!(store.read().unwrap(), Some(settings));
        let folder = std::fs::read_dir(store.file.parent().unwrap()).unwrap();
        assert_eq!(folder.count(), 1);
    }

    #[test]
    fn leaves_alone_what_it_does_not_understand() {
        let (_home, store) = store();
        std::fs::create_dir_all(store.file.parent().unwrap()).unwrap();
        for text in [
            "",
            "{",
            r#"{"recording":{"bitRate":0}}"#,
            r#"{"recording":{"bitRate":201}}"#,
            r#"{"recording":{"scale":60}}"#,
            r#"{"screenshot":{"frame":"yes"}}"#,
            r#"{"folder":"shots"}"#,
        ] {
            std::fs::write(&store.file, text).unwrap();
            assert_eq!(store.read().unwrap_err().code, Code::SettingsUnreadable);
            let error = store.change(|it| it.recording.scale = 50).unwrap_err();
            assert_eq!(error.code, Code::SettingsUnreadable, "{text}");
            assert_eq!(std::fs::read_to_string(&store.file).unwrap(), text);
        }
        // Another version may have more of them, or fewer.
        let other = r#"{"screenshot":{"frame":true,"new":2},"recording":{"new":3},"new":1}"#;
        std::fs::write(&store.file, other).unwrap();
        let settings = store.change(|it| it.recording.scale = 50).unwrap();
        assert!(settings.screenshot.frame);
        let text = std::fs::read(&store.file).unwrap();
        let saved: Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(
            [
                &saved["new"],
                &saved["screenshot"]["new"],
                &saved["recording"]["new"]
            ],
            [1, 2, 3]
        );
    }

    #[test]
    fn two_changes_at_once_are_both_kept() {
        let (_home, store) = store();
        for _ in 0..20 {
            store.change(|it| *it = Settings::default()).unwrap();
            std::thread::scope(|scope| {
                scope.spawn(|| store.change(|it| it.screenshot.frame = true).unwrap());
                scope.spawn(|| store.change(|it| it.recording.frame = true).unwrap());
            });
            let settings = store.read().unwrap().unwrap();
            assert!(settings.screenshot.frame && settings.recording.frame);
        }
    }

    #[test]
    fn says_if_they_cannot_be_saved() {
        let (home, _) = store();
        std::fs::write(home.path().join("file"), "").unwrap();
        let store = Store {
            file: home.path().join("file/settings.json"),
        };
        assert_eq!(
            store.change(|_| ()).unwrap_err().code,
            Code::SettingsNotSaved
        );
    }

    #[test]
    fn finds_the_file() {
        let mut host = Host {
            home: Some("/home/me".into()),
            ..Host::default()
        };
        let file = |host: &Host| Store::new(host).unwrap().file;
        if cfg!(target_os = "macos") {
            let usual = "/home/me/Library/Application Support/ADBuddy/settings.json";
            assert_eq!(file(&host), Path::new(usual));
        } else {
            let usual = Path::new("/home/me/.config/adbuddy/settings.json");
            assert_eq!(file(&host), usual);
            host.vars.insert("XDG_CONFIG_HOME".into(), "here".into());
            assert_eq!(file(&host), usual);
            host.vars.insert("XDG_CONFIG_HOME".into(), "/c".into());
            assert_eq!(file(&host), Path::new("/c/adbuddy/settings.json"));
        }
        host.home = None;
        host.vars.clear();
        assert!(Store::new(&host).is_err());
    }
}
