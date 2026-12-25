//! The `settings` command.

use std::path::Path;

use adbuddy_core::host::Host;
use adbuddy_core::settings::{Settings, Store};
use adbuddy_core::{Code, Error, Result};
use serde_json::{Value, json};

use crate::args::{SettingsArgs, SettingsCommand};

pub fn run(change: Option<&SettingsCommand>) -> Result<Value> {
    let store = Store::new(&Host::from_process())?;
    let saved = match change {
        None => store.read()?,
        Some(SettingsCommand::Set(args)) => {
            // Whoever reads it later may be in another folder.
            let folder = match args.folder.as_deref() {
                Some(folder) if folder != Path::new("default") => {
                    let whole = std::path::absolute(folder).map_err(|error| {
                        let message =
                            format!("--folder {} is no folder: {error}", folder.display());
                        Error::new(Code::Usage, message)
                    })?;
                    Some(Some(whole))
                }
                named => named.map(|_| None),
            };
            Some(store.change(|settings| apply(args, folder, settings))?)
        }
    };
    let mut data = json!(saved.clone().unwrap_or_default());
    data["file"] = json!(store.file);
    data["exists"] = saved.is_some().into();
    Ok(data)
}

fn apply(args: &SettingsArgs, folder: Option<Option<std::path::PathBuf>>, settings: &mut Settings) {
    fn set<T>(place: &mut T, value: Option<T>) {
        if let Some(value) = value {
            *place = value;
        }
    }
    set(&mut settings.folder, folder);
    let screenshot = &mut settings.screenshot;
    set(&mut screenshot.frame, args.screenshot_frame);
    set(&mut screenshot.keep_original, args.screenshot_keep_original);
    set(&mut screenshot.half_size, args.screenshot_half_size);
    set(&mut screenshot.label, args.screenshot_label);
    let recording = &mut settings.recording;
    set(&mut recording.bit_rate, args.recording_bit_rate);
    set(&mut recording.scale, args.recording_scale);
    set(&mut recording.show_taps, args.recording_show_taps);
    set(&mut recording.frame, args.recording_frame);
}
