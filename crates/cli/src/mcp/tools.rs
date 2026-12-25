//! What each tool is called with, and what it answers. Every tool runs `adbuddy` itself, so
//! there are no rules about devices or leases here.

use std::sync::LazyLock;

use serde_json::{Map, Value, json};

/// The tools with the arguments they take, as agents get to see them.
pub static TOOLS: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("tools.json")).expect("a test reads this file")
});

/// Why a tool did not do it.
#[derive(Debug)]
pub struct Failure {
    code: String,
    message: String,
    hint: Option<String>,
    details: Map<String, Value>,
}

impl Failure {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            hint: None,
            details: Map::new(),
        }
    }

    /// From the last line of a command that failed.
    pub fn of(error: &Value) -> Self {
        let text = |name: &str| error[name].as_str().unwrap_or_default().to_owned();
        let code = text("code");
        // The command's own is for a shell if it names a command or an option.
        let is_general = |hint: &&str| !hint.contains("adbuddy ") && !hint.contains("--");
        let general = error["hint"].as_str().filter(is_general);
        let hint = general.or_else(|| own_hint(&code)).map(str::to_owned);
        let mut details = error["details"].as_object().cloned().unwrap_or_default();
        if let Some(holder) = details.get_mut("holder").and_then(Value::as_object_mut) {
            // It is all it takes to act on somebody else's lease.
            holder.remove("lease");
        }
        details.remove("endedLease");
        Self {
            hint,
            message: text("message"),
            details,
            code,
        }
    }

    pub fn payload(self) -> Value {
        let mut payload = json!({ "error": self.message, "code": self.code });
        if let Some(hint) = self.hint {
            payload["hint"] = hint.into();
        }
        if !self.details.is_empty() {
            payload["details"] = self.details.into();
        }
        payload
    }
}

fn own_hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "NO_DEVICE" | "DEVICE_NOT_FOUND" => "Call list_devices to see what is connected.",
        "DEVICE_NOT_READY" => {
            "Call list_devices to see its state. If it is unauthorized, accept the prompt on the \
             device."
        }
        "EMULATOR_NOT_FOUND" => "Call list_emulators to see which there are.",
        "EMULATOR_ALREADY_RUNNING" => {
            "Someone may be using it. Use another emulator, or call this with quick_boot if you \
             started it earlier."
        }
        "EMULATOR_BOOT_TIMEOUT" => {
            "It may still be starting. Call this again with quick_boot to wait for it."
        }
        "LEASE_HELD" | "LEASE_RESERVED" | "LEASE_RUNNING_UNLEASED" => {
            "Someone else has it. Use another device, or tell the user. Screenshots, and \
             recordings without showsTaps, do not disturb them."
        }
        _ => return None,
    })
}

/// Checks a call against the tool's own description.
pub fn check(name: &str, arguments: &Map<String, Value>) -> Result<(), Failure> {
    let wrong = |message: String| Failure::new("USAGE", message);
    let tools = TOOLS.as_array().into_iter().flatten();
    let tool = tools
        .clone()
        .find(|tool| tool["name"] == name)
        .ok_or_else(|| wrong(format!("Unknown ADBuddy MCP tool: {name}.")))?;
    let schema = &tool["inputSchema"];
    for (key, value) in arguments {
        let expected = &schema["properties"][key];
        let number = value
            .as_f64()
            .filter(|number| number.fract() == 0.0 && number.abs() < 1e9);
        let problem = match expected["type"].as_str() {
            None => return Err(wrong(format!("Unknown tool argument: {key}."))),
            Some("boolean") if !value.is_boolean() => "a boolean".to_owned(),
            Some("string") if value.as_str().is_none_or(|text| text.trim().is_empty()) => {
                "a non-empty string".to_owned()
            }
            Some("integer") if number.is_none() => "an integer".to_owned(),
            _ => {
                let choices = expected["enum"].as_array();
                // 50.0 is 50 to whoever wrote it.
                let is_choice = |choice: &Value| match number {
                    Some(number) => choice.as_f64() == Some(number),
                    None => choice == value,
                };
                let (least, most) = (expected["minimum"].as_f64(), expected["maximum"].as_f64());
                if let Some(choices) = choices
                    && !choices.iter().any(is_choice)
                {
                    let choices: Vec<_> = choices
                        .iter()
                        .map(|it| it.as_str().map_or(it.to_string(), str::to_owned))
                        .collect();
                    format!("one of {}", choices.join(", "))
                } else if let (Some(number), Some(least), Some(most)) = (number, least, most)
                    && !(least..=most).contains(&number)
                {
                    format!("from {least} to {most}")
                } else {
                    continue;
                }
            }
        };
        return Err(wrong(format!("{key} must be {problem}.")));
    }
    for key in schema["required"].as_array().into_iter().flatten() {
        let key = key.as_str().unwrap_or_default();
        if !arguments.contains_key(key) {
            return Err(wrong(format!("Missing required argument: {key}.")));
        }
    }
    Ok(())
}

pub fn devices(data: &Value) -> Value {
    let devices = data["devices"].as_array().into_iter().flatten();
    let devices = devices.map(|device| {
        json!({
            "serial": device["serial"], "name": device["name"],
            "state": device["adbState"], "kind": device["kind"],
        })
    });
    json!({ "devices": devices.collect::<Vec<_>>() })
}

/// The AVDs with the emulators that run them.
pub fn emulators(avds: &Value, devices: &Value) -> Value {
    let devices = devices["devices"].as_array().into_iter().flatten();
    let avds = avds["avds"].as_array().into_iter().flatten();
    let emulators = avds.map(|avd| {
        // Two names can lead to the same folder.
        let is_running = |device: &&Value| {
            device["avd"]["path"] == avd["path"] && device["avd"]["name"] == avd["name"]
        };
        let mut devices = devices.clone();
        match devices.find(is_running) {
            Some(device) => {
                json!({ "name": avd["name"], "state": "running", "serial": device["serial"] })
            }
            None => json!({ "name": avd["name"], "state": "stopped" }),
        }
    });
    json!({ "emulators": emulators.collect::<Vec<_>>() })
}

pub fn started(name: &str, mode: &str, data: &Value) -> Value {
    let mut payload = json!({
        "name": name, "mode": mode, "serial": data["serial"], "state": "running",
    });
    if data["started"] == false {
        payload["note"] = "It was already running, so this call did not start it. Someone may be \
            using it: use or stop it only if you started it earlier, and otherwise use another \
            emulator."
            .into();
    }
    payload
}

pub fn screenshot(serial: &str, data: &Value) -> Value {
    let mut payload = json!({
        "serial": serial, "path": data["output"], "mediaType": "image/png",
    });
    for (name, field) in [
        ("originalPath", "original"),
        ("fiftyPercentPath", "halfSize"),
    ] {
        if data[field].is_string() {
            payload[name] = data[field].clone();
        }
    }
    payload
}

pub fn recording(id: &str, data: &Value) -> Value {
    let list = |name: &str| data[name].as_array().cloned().unwrap_or_default();
    let clips: Vec<_> = list("clips")
        .iter()
        .map(|clip| {
            let mut entry = json!({ "path": clip["output"] });
            if clip["original"].is_string() {
                entry["originalPath"] = clip["original"].clone();
            }
            entry
        })
        .collect();
    let mut payload = clips.first().cloned().unwrap_or_else(|| json!({}));
    payload["recordingId"] = id.into();
    payload["mediaType"] = "video/mp4".into();
    payload["clips"] = clips.into();
    let warnings: Vec<_> = list("warnings")
        .iter()
        .map(|warning| {
            let message = warning["message"].as_str().unwrap_or_default();
            match warning["file"].as_str() {
                Some(file) => format!("{file}: {message}"),
                None => message.to_owned(),
            }
        })
        .collect();
    if !warnings.is_empty() {
        payload["warning"] = warnings.join(" ").into();
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    fn problem(name: &str, arguments: Value) -> Option<String> {
        let failure = check(name, arguments.as_object().unwrap()).err()?;
        assert_eq!(failure.code, "USAGE");
        Some(failure.message)
    }

    #[test]
    fn hints_are_for_whoever_has_only_the_tools() {
        let hint = |code: &str, hint: &str| {
            Failure::of(&json!({ "code": code, "message": "", "hint": hint })).hint
        };
        let wait = "It is starting or stopping. Retry once in a minute.";
        assert_eq!(
            hint("EMULATOR_ALREADY_RUNNING", wait).as_deref(),
            Some(wait)
        );
        for foreign in ["Run adbuddy devices.", "Use --cold."] {
            let own = hint("EMULATOR_ALREADY_RUNNING", foreign).unwrap();
            assert!(own.contains("quick_boot"), "{own}");
            assert_eq!(hint("CAPTURE_FAILED", foreign), None);
        }
    }

    #[test]
    fn checks_arguments() {
        for (name, arguments, wanted) in [
            ("list_devices", json!({}), None),
            (
                "list_devices",
                json!({ "x": 1 }),
                Some("Unknown tool argument: x."),
            ),
            ("wipe", json!({}), Some("Unknown ADBuddy MCP tool: wipe.")),
            (
                "stop_emulator",
                json!({}),
                Some("Missing required argument: serial."),
            ),
            (
                "stop_emulator",
                json!({ "serial": " " }),
                Some("serial must be a non-empty string."),
            ),
            (
                "stop_emulator",
                json!({ "serial": 5 }),
                Some("serial must be a non-empty string."),
            ),
            (
                "start_emulator",
                json!({ "name": "A", "mode": "wipe" }),
                Some("mode must be one of quick_boot, cold_boot."),
            ),
        ] {
            assert_eq!(problem(name, arguments).as_deref(), wanted);
        }
        let record = |name: &str, value: Value| {
            let problem = problem(
                "start_screen_recording",
                json!({ "serial": "A", name: value }),
            );
            problem
                .unwrap_or_default()
                .replace(&format!("{name} must be "), "")
        };
        for (name, value, wanted) in [
            ("bitRateMegabitsPerSecond", json!(1), ""),
            ("bitRateMegabitsPerSecond", json!(200.0), ""),
            ("bitRateMegabitsPerSecond", json!(0), "from 1 to 200."),
            ("bitRateMegabitsPerSecond", json!(201), "from 1 to 200."),
            ("bitRateMegabitsPerSecond", json!(1.5), "an integer."),
            ("bitRateMegabitsPerSecond", json!(true), "an integer."),
            ("bitRateMegabitsPerSecond", json!(1e300), "an integer."),
            ("resolutionPercentage", json!(50), ""),
            ("resolutionPercentage", json!(50.0), ""),
            ("resolutionPercentage", json!(60), "one of 100, 75, 50, 25."),
            ("showsTaps", json!(false), ""),
            ("showsTaps", json!(1), "a boolean."),
            ("showsTaps", Value::Null, "a boolean."),
        ] {
            assert_eq!(record(name, value), wanted);
        }
    }

    #[test]
    fn a_refusal_gives_no_way_around_it() {
        let failure = Failure::of(&json!({
            "code": "LEASE_HELD", "message": "It is leased.",
            "hint": "Run `adbuddy lease recover`.",
            "details": { "holder": { "lease": "0123abcd", "purpose": "tests" }, "avd": "A" },
        }));
        let payload = failure.payload();
        assert_eq!(payload["details"]["holder"], json!({ "purpose": "tests" }));
        assert!(payload["hint"].as_str().unwrap().contains("another device"));
        assert!(!payload.to_string().contains("adbuddy"));

        let hint = |hint: &str| {
            Failure::of(&json!({ "code": "X", "message": "", "hint": hint })).payload()["hint"]
                .clone()
        };
        assert_eq!(hint("Ask the user."), "Ask the user.");
        assert_eq!(hint("Run adbuddy devices."), Value::Null);
        assert_eq!(hint("Add --overwrite."), Value::Null);
    }

    #[test]
    fn says_if_an_emulator_was_running_already() {
        let answer = |started: bool| {
            let data = json!({ "avd": "A", "serial": "emulator-5554", "started": started });
            super::started("A", "quick_boot", &data)
        };
        let new = json!({
            "name": "A", "mode": "quick_boot", "serial": "emulator-5554", "state": "running",
        });
        assert_eq!(answer(true), new);
        let note = answer(false)["note"].take();
        assert!(note.as_str().unwrap().contains("only if you started it"));
    }

    #[test]
    fn joins_avds_and_devices() {
        let avds = json!({ "avds": [
            { "name": "A", "path": "/a" }, { "name": "Alias", "path": "/a" }, { "name": "B", "path": "/b" },
        ] });
        let devices = json!({ "devices": [
            { "serial": "PHONE", "avd": null },
            { "serial": "emulator-5554", "avd": { "name": "A", "path": "/a" } },
        ] });
        assert_eq!(
            emulators(&avds, &devices)["emulators"],
            json!([
                { "name": "A", "state": "running", "serial": "emulator-5554" },
                { "name": "Alias", "state": "stopped" },
                { "name": "B", "state": "stopped" },
            ])
        );
    }
}
