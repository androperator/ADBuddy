//! The next step for whoever ran a command. Wording may change at any time.
//!
//! A hint says what the message does not: the safe next command, and the obvious wrong move.
//! It never repeats what another holder wrote, nor their lease ID, which is all it takes to
//! act on their lease. Only the caller's own lease and well-formed names are filled in.

use adbuddy_core::{Code, Error};
use serde_json::{Map, Value};

use crate::args::Lease;

const CANNOT_TELL: &str = "Retry once in a few seconds. If it fails again, report the message to \
    the user: a sandbox or a permission can block ps, lsof or the AVD folder. Do not restart the \
    ADB server: others share it.";
const IN_BETWEEN: &str = "It is starting or stopping. Retry once in a minute. If it is still in \
    that state, use another AVD and tell the user.";
const STILL_CHANGING: &str = "It is starting or stopping. Retry once in a minute. If nothing \
    changes, report it to the user.";
const NOT_YOURS_ANYMORE: &str = "This lease no longer covers the running device. Stop sending it \
    commands.";

/// What goes into the hints, taken from an error's details or a result.
struct Names {
    lease: String,
    avd: String,
    serial: String,
    phone: String,
}

impl Names {
    fn of(value: &dyn Fn(&str) -> Option<String>) -> Self {
        let checked = |name: &str, is_fine: fn(&str) -> bool, otherwise: &str| {
            let value = value(name).filter(|text| is_fine(text));
            value.unwrap_or_else(|| otherwise.into())
        };
        Self {
            lease: checked("lease", is_lease, "ID"),
            avd: checked("avd", is_name, "NAME"),
            serial: checked("serial", is_name, "SERIAL"),
            phone: checked("phone", is_name, "SERIAL"),
        }
    }

    fn acquire(&self, options: &str) -> String {
        format!("`adbuddy lease acquire {options}--purpose P`")
    }

    fn check(&self) -> String {
        format!("`adbuddy lease check --lease {}`", self.lease)
    }

    fn renew(&self) -> String {
        format!("`adbuddy lease renew --lease {}`", self.lease)
    }

    fn restart(&self) -> String {
        format!("`adbuddy lease restart --lease {}`", self.lease)
    }

    fn release(&self) -> String {
        format!("`adbuddy lease release --lease {}`", self.lease)
    }

    fn stop(&self) -> String {
        format!("`adbuddy lease release --lease {} --stop`", self.lease)
    }

    fn recover(&self) -> String {
        format!("`adbuddy lease recover --avd {}`", self.avd)
    }
}

fn is_lease(text: &str) -> bool {
    text.len() == 8 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// An AVD, or anything adb calls a device, that is one word in a shell.
fn is_name(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_alphanumeric())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
}

fn text_of(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_owned)
}

pub fn for_error(error: &Error) -> Option<String> {
    let details = &error.details;
    let hint = next_step(error);
    let names = Names::of(&|name| text_of(details.get(name)));
    let says = |text: &str| hint.as_ref().is_some_and(|hint| hint.contains(text));
    let has_lease = details.contains_key("lease");
    // A start without a lease names the emulator's log.
    let has_started = details.contains_key("avd")
        && details.contains_key("log")
        // By now it is someone else's.
        && !details.contains_key("holder");
    // Any error may come after a lease was made, or an emulator started, and nothing else
    // would say so.
    let is_told = details.contains_key("leaseKept")
        || details.contains_key("records")
        || matches!(
            error.code,
            // It has ended, or is as it was.
            Code::LeaseNotFound | Code::LeaseWrongDevice | Code::PhoneOnHold
        )
        || if has_lease {
            says(&names.lease)
        } else {
            says(&names.recover()) || says(&format!("`adbuddy emulator stop {}`", names.avd))
        };
    if is_told || !(has_lease || has_started) {
        return hint;
    }
    let end = if details.contains_key("phone") {
        names.release()
    } else {
        names.stop()
    };
    let left = if has_lease {
        format!(
            "You may still hold lease {}. If you do not go on with it, run {end} before you \
             acquire another.",
            names.lease
        )
    } else if error.code == Code::EmulatorStartFailed {
        // It has ended.
        return hint;
    } else {
        format!(
            "The emulator may be running. If you do not go on with it, run `adbuddy emulator stop \
             {}`. If that is refused, try again in a minute.",
            names.avd
        )
    };
    Some(hint.map_or(left.clone(), |hint| format!("{hint} {left}")))
}

/// For the reasons that have one clear meaning. None of these names a command that removes an
/// app: its data would be gone.
fn for_refused(reason: Option<&Value>) -> String {
    match reason.and_then(Value::as_str) {
        Some("INSTALL_FAILED_VERSION_DOWNGRADE") => {
            "The device has a newer version of this app. Install one that is at least as new."
        }
        Some("INSTALL_FAILED_INSUFFICIENT_STORAGE") => {
            "The device has too little free space. Ask the user what can be removed."
        }
        Some("INSTALL_FAILED_NO_MATCHING_ABIS") => {
            "The APK has no code for this device's processor. Build it for that, or use another \
             device."
        }
        Some("INSTALL_FAILED_OLDER_SDK") => {
            "The app needs a newer version of Android. Use another device."
        }
        Some("INSTALL_FAILED_UPDATE_INCOMPATIBLE") => {
            "The app on the device was signed with another key. It would have to be removed first, \
             which deletes its data, so ask the user."
        }
        Some("INSTALL_PARSE_FAILED_NO_CERTIFICATES") => "The APK is not signed. Sign it first.",
        _ => "details.adbOutput has all that the device said about it.",
    }
    .into()
}

fn boot_again(names: &Names) -> String {
    format!(
        "You still hold this lease. Run {} to boot it again. If restart is refused, or you are \
         done, run {}.",
        names.restart(),
        names.stop()
    )
}

fn next_step(error: &Error) -> Option<String> {
    let details = &error.details;
    let is = |name: &str, wanted: &str| details.get(name).is_some_and(|value| value == wanted);
    let on = |name: &str| details.get(name) == Some(&Value::Bool(true));
    let has = |name: &str| details.get(name).is_some_and(|value| !value.is_null());
    let names = Names::of(&|name| text_of(details.get(name)));
    let avd = &names.avd;
    if let Some(records) = details.get("records").and_then(Value::as_array) {
        let hint = for_recover(error.code, records);
        return Some(if has("adbServer") {
            format!("The ADB server did not start; details.adbServer says why. {hint}")
        } else {
            hint
        });
    }

    let hint = match error.code {
        Code::Usage if has("setOnly") => "Set only ADBUDDY_LEASE.",
        Code::Usage => "Run adbuddy --help, or --help after a command.",
        Code::AdbNotFound => {
            "Install Android SDK Platform-Tools, or say where adb is with --adb, --sdk or \
             ANDROID_HOME."
        }
        Code::AdbInvalid => "Correct the option or variable named in details, or leave it out.",
        Code::EmulatorAlreadyRunning if on("deleted") => {
            "The files of this AVD are gone, but an emulator still runs it. Choose another name, or \
             ask the user to close that emulator."
        }
        _ if is("outcome", "unknown") => {
            "See what is on the device before you run this again: it may have been done. adbuddy \
             devices shows whether the device answers."
        }
        Code::NoForegroundApp => {
            "Open the app on the device, or name its package instead of --foreground. The screen \
             must be on and unlocked."
        }
        Code::ApkInvalid => "Name a complete .apk file. App bundles and split APKs do not work.",
        Code::ApkNotLaunchable => "It is installed. It has no screen that can be opened.",
        Code::InstallFailed => return Some(for_refused(details.get("reason"))),
        Code::AppActionFailed => {
            "details.done names the steps that worked, and details.adbOutput has what the device \
             said. Check that the package is installed and has the right name."
        }
        Code::DeviceSettingFailed if is("step", "unsupported") => {
            "The device's maker left this out. Choose another kind, or use another device."
        }
        Code::DeviceSettingFailed if is("step", "refresh") => {
            "The setting is on the device. Restart the app you look at, such as with `adbuddy app \
             restart PACKAGE`."
        }
        Code::DeviceSettingFailed if is("step", "verify") => {
            "Look at the device to see which setting it has. If it is the wrong one, change it in \
             Android's Settings, which `adbuddy device open-settings` opens."
        }
        Code::DeviceSettingFailed => {
            "Nothing was changed. This may need a newer version of Android; `adbuddy device show` \
             says which one it is. The setting may also be in Android's Settings, which `adbuddy \
             device open-settings` opens."
        }
        Code::OpenFailed => {
            "details.adbOutput has the reason. Check that the device has an app for this, and that \
             its screen is unlocked."
        }
        Code::Timeout if has("tool") => {
            "Try again. If the command has --timeout, it can wait longer. No AVD was changed. If \
             it happens again, tell the user which program hangs."
        }
        Code::Timeout => {
            "Run adbuddy devices to see whether the device still answers. If the command has \
             --timeout, it can wait longer."
        }
        Code::NoDevice => "Run adbuddy devices to see what is connected.",
        Code::DeviceNotFound => {
            "Run adbuddy devices to see what is connected. Without --device, the serial comes from \
             ANDROID_SERIAL."
        }
        Code::DeviceAmbiguous => {
            "Name one with --device. If they share a serial, add --transport-id."
        }
        Code::DeviceReplaced if !has("transportIds") => {
            "Another device has this serial now. Run adbuddy devices, and choose again."
        }
        Code::LogcatFailed => {
            "details.adbOutput has the reason, if the device gave one. If it happens again, run \
             adbuddy devices to see whether the device is still ready."
        }
        Code::AppNotInstalled => {
            "Check the package. --follow and --for also show the entries of an app that is installed \
             later."
        }
        Code::DeviceReplaced => {
            "Nothing was done. Run adbuddy devices, make sure that it is the device you want, and \
             use its new transportId."
        }
        Code::DeviceNotReady => {
            "Run adbuddy devices to see its state. If it is unauthorized, accept the prompt on the \
             device."
        }
        Code::SettingsUnreadable => {
            "The file is as it was. Ask the user to correct it, or to delete it to begin anew. \
             ADBuddy uses it too."
        }
        Code::SettingsNotSaved => "The settings are as they were. Report the message to the user.",
        Code::OutputExists => "Choose another file, or add --overwrite to replace it.",
        Code::MediaHelperMissing | Code::ImageProcessingFailed => {
            "Leave out the options that draw, such as --frame, to get only what is on the screen."
        }
        Code::RecorderMissing => {
            "Run the adbuddy in ADBuddy.app, at Contents/Helpers/adbuddy. Without a window, use \
             adbuddy screenshot."
        }
        Code::MirrorFailed | Code::RecordingFailed if !has("recorderOutput") => {
            "Try once more. If it fails again, report the message to the user."
        }
        Code::MirrorFailed | Code::RecordingFailed => {
            "details.recorderOutput has the reason. If the device restarted or was busy, try once \
             more."
        }
        Code::DroidsimNotSetUp => {
            "Tell the user what is missing. DroidSim is a part of Google's Android CLI, which \
             adbuddy does not install. Without it, use an emulator."
        }
        Code::DroidsimAlreadyOpen => {
            "The window can be somebody else's. If you opened it, close it with `adbuddy droidsim \
             stop INSTANCE`, with the name in details.instance. If not, choose another --profile."
        }
        Code::DroidsimFailed if is("step", "adbd") => {
            "The app itself is not affected. `adbuddy droidsim stop INSTANCE` closes its window and \
             what is left of it."
        }
        Code::DroidsimFailed if is("step", "app") => {
            "`adbuddy droidsim profiles` lists what --profile can be. If the app itself crashed, \
             DroidSim may lack something that it needs: try it on an emulator."
        }
        Code::DroidsimFailed => "Try once more. If it fails again, report the message to the user.",
        Code::HeadUnitNotInstalled if has("hasSdk") => {
            "Say where the Android SDK is with --sdk or ANDROID_HOME, or install one with Android \
             Studio."
        }
        Code::HeadUnitNotInstalled if on("license") => {
            "Nothing was downloaded. Ask the user whether they accept the Android SDK licenses, \
             and only if they do, add --accept-licenses."
        }
        Code::HeadUnitNotInstalled if has("license") => {
            "Check the network connection and the free disk space, and retry once. If it fails \
             again, report the message to the user."
        }
        Code::HeadUnitNotInstalled => {
            "Install it with `adbuddy head-unit install`, or name the Android SDK that has it with \
             --sdk."
        }
        Code::HeadUnitProtectionMissing => {
            "Report the message to the user. Do not start the head unit any other way."
        }
        Code::HeadUnitFailed if is("step", "open") => {
            "Make sure that the screen is unlocked. `adbuddy head-unit status --device SERIAL` \
             shows whether Android Auto is installed."
        }
        Code::HeadUnitFailed if is("step", "tunnel") => {
            "Run adbuddy devices to see whether the device still answers. If it does, try once \
             more, and if that fails too, report the message to the user."
        }
        Code::HeadUnitFailed => {
            "The phone must be unlocked, with the head unit server started in Android Auto's \
             developer settings. `adbuddy head-unit status --device SERIAL` shows whether it runs."
        }
        Code::CaptureFailed | Code::InvalidImage => {
            "Try again. If you used --display, check the ID. Do not use a partial file as a \
             screenshot."
        }

        Code::LeaseHeld if !has("holder") => IN_BETWEEN,
        Code::LeaseHeld => return Some(for_held(details, &names)),
        Code::LeaseRunningUnleased if on("retryable") => IN_BETWEEN,
        Code::LeaseRunningUnleased => {
            let reclaim = if on("reclaiming") { "--reclaim " } else { "" };
            let options = format!("--avd {avd} {reclaim}--take-running ");
            return Some(format!(
                "Someone may be using this emulator without a lease. Use another AVD. Only if you \
                 started this emulator, or the user confirms nobody is using it, run {}.",
                names.acquire(&options)
            ));
        }
        Code::LeaseReserved if has("path") => {
            "A lease or another command still needs the folder. Use another name, or ask the user."
        }
        Code::LeaseReserved => {
            return Some(format!(
                "Another command is starting, stopping or changing this AVD. Retry once in a \
                 minute. If it stays reserved after that command has ended, {} clears what it left.",
                names.recover()
            ));
        }
        Code::LeaseNoneAvailable if on("retryable") => {
            "Relax --api, --form or --playstore if the task allows, or run the acquire once with \
             --wait 15m. If that fails too, more waiting will not help: `adbuddy lease status` \
             shows which AVDs are stale or running without a lease. Report those to the user."
        }
        Code::LeaseNoneAvailable => {
            "Waiting will not help: every match is blocked (details.excluded). Relax the request, \
             or report it to the user."
        }
        Code::LeaseNoMatchingAvd => {
            "`adbuddy lease status` lists each AVD's name, api, form and playStore. Watches, TVs \
             and cars are matched only with --form or --avd."
        }
        Code::LeaseMaintenance => {
            "Someone has paused new leases. Check, renew and release still work. Do not turn \
             maintenance off; ask the user."
        }

        Code::LeaseNotFound if !has("lease") => {
            "Nothing is on record for this AVD, so there is nothing to clear. `adbuddy lease \
             status` shows the names of all AVDs."
        }
        Code::LeaseNotFound if has("log") => {
            return Some(format!(
                "Another command ended or restarted this lease during its boot. Run {}. If the \
                 lease is not found, stop using its device and acquire a new lease.",
                names.check()
            ));
        }
        Code::LeaseNotFound => {
            "This lease has ended, or the ID is wrong. Stop using its device and acquire a new lease."
        }
        Code::LeaseExpired => {
            return Some(format!(
                "Run {}, then {} before using the device again.",
                names.renew(),
                names.check()
            ));
        }
        Code::LeaseNotReady if is("state", "booting") => {
            return Some(format!(
                "The command booting it has not finished. If that command was killed or timed \
                 out, run {}.",
                names.restart()
            ));
        }
        Code::LeaseNotReady if is("state", "stopping") => {
            return Some(format!(
                "Run {} to finish stopping it. If the lease is not found, it has already ended.",
                names.stop()
            ));
        }
        Code::LeaseMarkerFailed if !has("lease") => {
            "No lease was granted, because the emulator could not be marked as leased. Run the \
             acquire again once. If it fails again, name another AVD with --avd."
        }
        // This boot was the lease's own, so `check` would refuse from now on.
        Code::LeaseBootUnconfirmed if has("lease") && has("log") => {
            return Some(boot_again(&names));
        }
        Code::LeaseNotReady | Code::LeaseMarkerFailed => return Some(boot_again(&names)),
        Code::LeaseWrongDevice if has("phone") => {
            return Some(format!(
                "This lease holds a phone, which leases never start, stop or restart. Use only a \
                 serial from {}. When done, run {}.",
                names.check(),
                names.release()
            ));
        }
        Code::LeaseWrongDevice if has("serial") || (has("avd") && !has("avdGone")) => {
            "Use only the device this lease holds, given in details."
        }
        Code::LeaseWrongDevice | Code::LeaseMarkerMismatch => {
            return Some(format!(
                "{NOT_YOURS_ANYMORE} Run {}, then {} for any free AVD.",
                names.release(),
                names.acquire("")
            ));
        }
        Code::LeaseRebooted => {
            let options = format!("--avd {avd} --take-running ");
            return Some(format!(
                "This is still your emulator, but it rebooted, so your lease no longer covers it. \
                 To go on with it, run {}, then {}.",
                names.release(),
                names.acquire(&options)
            ));
        }
        Code::LeaseBootUnconfirmed if on("recover") => {
            return Some(format!(
                "The previous holder's emulator does not answer. Use another AVD. Run {} only \
                 after the holder or the user confirms that work has stopped.",
                names.recover()
            ));
        }
        Code::LeaseBootUnconfirmed if has("lease") => {
            return Some(format!(
                "This device does not answer; it may be rebooting or hung. If you are done with \
                 it, run {}. Otherwise run {} once more in a minute; if that fails too, run {}.",
                names.stop(),
                names.check(),
                names.restart()
            ));
        }
        Code::LeaseBootUnconfirmed => {
            "No lease was granted, because the emulator does not answer. Run the acquire again \
             once. If it fails again, name another AVD with --avd."
        }

        Code::EmulatorBootTimeout | Code::EmulatorStartFailed if on("recover") && !has("lease") => {
            return Some(format!(
                "This start left a record. Read details.log, the emulator's output, for the cause. \
                 Run {}, then start it once more. If it fails again, report the cause to the user.",
                names.recover()
            ));
        }
        Code::EmulatorBootTimeout | Code::EmulatorStartFailed if on("recover") => {
            return Some(format!(
                "You still hold lease {}, but restart and release may refuse it. Read details.log, \
                 the emulator's output, for the cause. Run {}, which ends the lease. If it says \
                 that the lease is still being stopped, run it again after five minutes. Then \
                 acquire once more. If that fails too, report the cause to the user.",
                names.lease,
                names.recover()
            ));
        }
        Code::EmulatorBootTimeout if on("leaseKept") => {
            return Some(format!(
                "You still hold this lease. Run `adbuddy lease restart --lease {} --boot-timeout \
                 5m` once. If that fails too, run {} and report details.log, the emulator's \
                 output, to the user.",
                names.lease,
                names.stop()
            ));
        }
        // Without a lease, the emulator is left as it is. If this did not start it, it may be
        // someone else's.
        Code::EmulatorBootTimeout if !details.contains_key("leaseKept") && !has("log") => {
            return Some(format!(
                "It may only need longer. Run `adbuddy emulator start {avd} --reuse \
                 --boot-timeout 5m` once. If that fails too, use another AVD and report it to \
                 the user. Stop it only if you started it, or the user says so."
            ));
        }
        Code::EmulatorBootTimeout if !details.contains_key("leaseKept") => {
            return Some(format!(
                "It may only need longer. Run `adbuddy emulator start {avd} --reuse \
                 --boot-timeout 5m` once. If that fails too, run `adbuddy emulator stop {avd}` \
                 and report details.log, the emulator's output, to the user."
            ));
        }
        Code::EmulatorBootTimeout => {
            "No lease was kept. Acquire again once with --boot-timeout 5m. If that fails too, use \
             another AVD and report details.log, the emulator's output, to the user."
        }
        Code::EmulatorStartFailed if !on("exited") && has("log") => {
            "Read details.log, the emulator's output, for the cause. Run adbuddy devices to see \
             what is running before you start it again."
        }
        Code::EmulatorStartFailed if !on("exited") => return None,
        Code::EmulatorStartFailed if on("leaseKept") => {
            return Some(format!(
                "Read details.log, the emulator's output, for the cause. You still hold this \
                 lease. Run {} once. If that fails too, run {} and report the cause to the user.",
                names.restart(),
                names.stop()
            ));
        }
        Code::EmulatorStartFailed if on("wasUp") => {
            "Android had started, so somebody may have closed the emulator. Ask the user before \
             you start it again, or use another AVD."
        }
        Code::EmulatorStartFailed => {
            "Read details.log, the emulator's output, for the cause. Nothing was left behind, so \
             you can start it once more. If it exits again, use another AVD and report the cause \
             to the user."
        }
        Code::EmulatorAlreadyRunning if on("retryable") => STILL_CHANGING,
        Code::EmulatorAlreadyRunning => {
            return Some(format!(
                "Someone may be using it. To use it as it is, run `adbuddy emulator start {avd} \
                 --reuse`. Stop it only if you started it, or the user says so."
            ));
        }
        Code::EmulatorNotFound => "Run adbuddy avds to see the AVDs and what is wrong with them.",
        Code::EmulatorNotRunning if on("retryable") => STILL_CHANGING,
        Code::EmulatorNotRunning => "Run adbuddy devices to see what is running.",
        Code::EmulatorSetupFailed if has("lease") => {
            "The emulator is up and stays. Repeat the command once. If that fails too, go on \
             without Developer Options or report it to the user."
        }
        Code::EmulatorSetupFailed => {
            "The emulator is up and stays. Repeat the command once with --reuse, and without \
             --mode. If that fails too, go on without Developer Options or report it to the user."
        }
        Code::EmulatorStopFailed => {
            "Run adbuddy devices to see whether it is still there. If it is, repeat the command \
             once. If that fails too, report it to the user."
        }
        Code::EmulatorUnknownAvd if on("retryable") => {
            "It may still be starting, and could be this AVD. Retry once in a minute. If it still \
             does not answer, leave it alone and tell the user."
        }
        Code::EmulatorUnknownAvd => {
            "Something else runs this emulator, such as Gradle or another account. Leave it alone, \
             or ask the user."
        }
        Code::LeaseNotGone if has("lease") => {
            return Some(format!(
                "The emulator may still be running, and you still hold this lease. Run {}. If \
                 that is refused too, run {}. If it says that the lease is still being stopped, \
                 run it again after five minutes. If it is refused then, report it to the user.",
                names.stop(),
                names.recover()
            ));
        }
        Code::LeaseNotGone => {
            return Some(format!(
                "This emulator may still be running. Use another AVD. If you or its last holder \
                 are done with it, or the user says so, run {}.",
                names.recover()
            ));
        }
        Code::LeasePortBusy if has("lease") => {
            return Some(format!(
                "Retry the restart once. If the port is still taken, run {} and acquire again \
                 without --port.",
                names.stop()
            ));
        }
        Code::LeasePortBusy if has("port") || has("serial") => {
            "Omit --port unless a tool needs that exact serial."
        }
        Code::LeasePortBusy => {
            "Every emulator port is in use. Release and stop the leases you no longer need, then \
             retry. If none are yours, tell the user."
        }

        Code::PhoneOnHold => {
            "The phone's owner has taken it back. Stop using it now, including any run in \
             progress. Ask the user. Do not end the hold unless they tell you to."
        }
        Code::PhoneNotConnected => {
            "`adbuddy lease status` lists connected phones. If details.unreadable shows this one as \
             unauthorized, its owner must accept the USB debugging prompt. Do not switch to another \
             phone unless the task allows it."
        }
        Code::PhoneUnidentified if has("phones") => {
            "Name the phone by its hardware serial from details.phones."
        }
        Code::PhoneUnidentified => {
            "This phone cannot be leased safely as connected. Do not use it; report it to the user."
        }

        Code::AdbQueryFailed => {
            return Some(format!(
                "Nothing is confirmed; the message says which check failed. {CANNOT_TELL}"
            ));
        }
        Code::LeaseLockTimeout if !has("holders") => {
            "Other lease commands are at work. Retry once in a minute. If it fails again, report it \
             to the user. Do not delete or edit lease files."
        }
        Code::LeaseLockTimeout => {
            "Another lease command is running. Retry once in a minute. If it fails again, report \
             details.holders to the user. Do not kill those processes or delete the lock file."
        }
        Code::LeaseStoreError => {
            "If you run in a sandbox, allow writes to the lease folder named in the message. Do not \
             delete or edit lease files; report this to the user if it persists."
        }
        Code::LeaseUnsupportedPlatform => {
            "Nothing here keeps others off a device. Ask the user which one you may use."
        }
        Code::LeasesNotReady => {
            "To test adbuddy itself, do what the message asks for, and leave this Mac's real leases \
             alone. To use a device, take an installed adbuddy, with ADBUDDY_TEST_LEASE_ROOT unset. \
             Do not use a device without a lease instead."
        }
        Code::LeaseEndpointMismatch => {
            "This record belongs to the ADB server in details.recorded. If the lease is yours, \
             rerun with the ADB environment you acquired it with."
        }
        Code::LeaseRemoteEndpoint => {
            "Run this on the Mac that runs the emulators, with the variable in details.source \
             unset or naming a local port."
        }
        Code::LeaseCorruptRecord => {
            "Use another device and report details.file to the user. Do not edit or delete it; \
             recover does not clear it."
        }
        Code::LeaseConflictingRecords => {
            return Some(format!(
                "Use another AVD. Run {} only after `adbuddy lease status` and the user confirm \
                 nobody is using this one: it can stop its emulator.",
                names.recover()
            ));
        }
        Code::AndroidSdkToolMissing if has("tool") => {
            "Install Android SDK Command-line Tools (latest) in Android Studio's SDK Manager, or \
             say where the Android SDK is with --sdk or ANDROID_HOME."
        }
        Code::SystemImageNotInstalled => {
            "Run `adbuddy emulator images --installed` and choose one of those. If none will do, \
             ask the user before you download another: `adbuddy emulator images` lists them."
        }
        Code::AndroidAvdAlreadyExists => {
            "Choose another name, or use this AVD. Only if the user wants everything on it gone, \
             add --replace."
        }
        Code::AndroidAvdCreateFailed | Code::EmulatorDeleteFailed if has("notPutBack") => {
            "The AVD's files were moved aside and could not be put back. details.notPutBack says \
             where they are now. Do not touch them, and report it to the user now: \
             creating another AVD erases them when they are a day old."
        }
        Code::AndroidAvdCreateFailed if on("made") => {
            "The AVD was made, and is gone or broken already. Look with `adbuddy avds` \
             before you make it again."
        }
        Code::AndroidAvdCreateFailed => {
            "Nothing was changed. `adbuddy emulator profiles` and `adbuddy emulator images \
             --installed` list what --profile and --image can be. If they are right, report the \
             message to the user."
        }
        Code::AndroidCatalogQueryFailed => {
            "Check the network connection and retry once. If it fails again, report the message \
             to the user: the SDK's command-line tools may need Java or an update."
        }
        Code::AndroidSystemImageInstallFailed if on("license") => {
            "Nothing was downloaded. Ask the user whether they accept the Android SDK licenses, \
             and only if they do, add --accept-licenses."
        }
        Code::AndroidSystemImageInstallFailed => {
            "Check the network connection and the free disk space, and retry once. If it fails \
             again, report the message to the user."
        }
        Code::AvdFolderShared => {
            "Nothing was changed. Do not delete the files yourself. Use another AVD, and report \
             the message to the user."
        }
        Code::EmulatorDeleteFailed => {
            "Do not delete the files yourself. Run adbuddy avds to see what is there, and report \
             the message to the user."
        }
        Code::AndroidSdkToolMissing => {
            "Install the Android Emulator, or say where the Android SDK is with --sdk or \
             ANDROID_HOME."
        }
        Code::Canceled if on("leaseKept") => {
            return Some(format!(
                "You still hold this lease. If you are done, run {}. To go on, run {}.",
                names.stop(),
                names.restart()
            ));
        }
        Code::Canceled if has("avd") && !has("lease") && !has("log") => {
            return Some(format!(
                "The emulator goes on. To go on with it, run `adbuddy emulator start {avd} \
                 --reuse`."
            ));
        }
        Code::Canceled if has("avd") && !has("lease") => {
            return Some(format!(
                "The emulator may be running. If you do not need it, run `adbuddy emulator stop \
                 {avd}`. To go on, run `adbuddy emulator start {avd} --reuse`. If that is refused, \
                 try again in a minute."
            ));
        }
        Code::AdbFailed
        | Code::Canceled
        | Code::UnsupportedDevice
        | Code::AvdHomeUnreadable
        | Code::OutputFailed
        | Code::LeaseOptionRefused => return None,
    };
    Some(hint.into())
}

fn for_held(details: &Map<String, Value>, names: &Names) -> String {
    let is_stale = !details["holder"]["staleReason"].is_null();
    let Names { avd, phone, .. } = names;
    let is_phone = details.get("phone").is_some_and(|phone| !phone.is_null());
    match (is_phone, is_stale) {
        (true, true) => format!(
            "This lease is stale, but its holder may still be working. If it is your own, renew or \
             release it. Otherwise ask the user. Run {} only after the holder or the user confirms \
             that work has stopped.",
            names.acquire(&format!("--phone {phone} --reclaim "))
        ),
        (true, false) => format!(
            "This phone is leased. If the lease is your own (`adbuddy lease status` shows its \
             worktree and purpose), use its ID: `adbuddy lease check --lease ID` returns the \
             phone's current serial. If it is not, do not use its ID: run {} once, and if that \
             fails too, ask the user. Expiry alone does not free it.",
            names.acquire(&format!("--phone {phone} --wait 15m "))
        ),
        (false, true) => format!(
            "This lease is stale, but its holder may still be working. If it is your own, renew or \
             release it. Otherwise use another AVD. Only after the holder or the user confirms that \
             work has stopped, run {}, or {} if that AVD was deleted.",
            names.acquire(&format!("--avd {avd} --reclaim ")),
            names.recover()
        ),
        (false, false) => format!(
            "This is leased; `adbuddy lease status` shows each lease's worktree and purpose. If \
             the lease is your own, use its ID. If it is not, do not use its ID: run {} for any \
             free AVD. Expiry alone does not free this one.",
            names.acquire("")
        ),
    }
}

/// `lease recover` left something behind. Running it again is rarely the answer.
fn for_recover(code: Code, records: &[Value]) -> String {
    let is_being_stopped =
        |entry: &Value| entry["code"] == "LEASE_HELD" && entry["state"] == "stopping";
    match code {
        Code::LeaseHeld if records.iter().any(is_being_stopped) => {
            "This lease is still being stopped. If it is yours, run recover again once five minutes \
             have passed since that stop began. If it is not, use another AVD."
                .into()
        }
        Code::LeaseHeld => {
            "Recover does not touch a live lease. Leave it and use another AVD.".into()
        }
        Code::LeaseReserved => {
            "Another command is still starting this AVD. Use another AVD, or retry once in five \
             minutes; if it is still reserved then, tell the user."
                .into()
        }
        Code::AdbQueryFailed => {
            format!("Some of it could not be checked, so its record was kept. {CANNOT_TELL}")
        }
        Code::LeaseEndpointMismatch => {
            "A record belongs to another ADB server. Use another AVD and report details.records to \
             the user."
                .into()
        }
        Code::LeaseNotGone => {
            "Recover could not confirm it stopped. Do not kill processes or delete records. Use \
             another AVD and report details.records to the user."
                .into()
        }
        _ => {
            "Recover could not clear every record. Do not edit or delete record files. Use another \
             AVD and report details.records to the user."
                .into()
        }
    }
}

/// For a list of devices or AVDs that is empty.
pub fn for_list(data: &Value) -> Option<&'static str> {
    let nothing = |list: &str| data[list].as_array().is_some_and(Vec::is_empty);
    if nothing("devices") {
        Some("Nothing is connected. Connect a phone with USB debugging on, or start an emulator.")
    } else if nothing("avds") {
        Some("There are no AVDs in this folder. If you expected some, check ANDROID_AVD_HOME.")
    } else {
        None
    }
}

/// For a lease command that worked, but whose result invites a mistake.
pub fn for_lease(command: &Lease, data: &Value) -> Option<String> {
    let names = Names::of(&|name| text_of(data.get(name)));
    let serial = &names.serial;
    match command {
        Lease::Acquire(args) if args.phone.is_some() => Some(format!(
            "Use only {serial}, and name it in every device command. Its serial can change; {} \
             returns the current one. Before expiresAt, run {}. When done, run {}.",
            names.check(),
            names.renew(),
            names.release()
        )),
        Lease::Acquire(_) => Some(format!(
            "Use only {serial}, and name it in every device command. Before expiresAt, run {}. When \
             done, run {}, or {} to shut the emulator down too.",
            names.renew(),
            names.release(),
            names.stop()
        )),
        Lease::Restart { .. } => Some(format!(
            "Use {serial} from now on; it can change on restart."
        )),
        Lease::Check { .. } => {
            let left = data["expiresInSeconds"]
                .as_i64()
                .filter(|left| *left < 300)?;
            Some(format!(
                "Expires in {left} s. Run {} before a long step.",
                names.renew()
            ))
        }
        _ => None,
    }
}

#[cfg(all(test, target_os = "macos"))]
#[path = "../tests/support/true_hints.rs"]
mod true_hints;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use clap::Parser;
    use serde_json::json;

    use super::*;
    use crate::args::{Cli, Command};

    const HOLDER: &str = "dead0bee";

    fn holder(stale_reason: Value) -> Value {
        json!({
            "lease": HOLDER, "purpose": "SENTINEL", "staleReason": stale_reason,
            "owner": { "label": "SENTINEL", "worktree": "SENTINEL", "host": "SENTINEL" },
        })
    }

    /// Each kind of error that has a hint of its own, as leases report it.
    pub(super) fn errors() -> Vec<(&'static str, Code, Value)> {
        let live = holder(Value::Null);
        let stale = holder("expired".into());
        let kept = json!({ "id": HOLDER, "file": "SENTINEL", "action": "kept" });
        let left = |code: &str, state: &str| {
            let mut entry = kept.clone();
            entry["code"] = code.into();
            entry["state"] = state.into();
            json!({ "records": [entry] })
        };
        let avd = json!({ "avd": "Pixel" });
        let lease = json!({ "lease": "0123abcd" });
        let booting = json!({ "lease": "0123abcd", "log": "/l" });
        let mine = |more: Value| {
            let mut details = json!({ "lease": "0123abcd", "avd": "Pixel", "log": "/l" });
            details
                .as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            details
        };
        use Code::*;
        vec![
            (
                "live",
                LeaseHeld,
                json!({ "avd": "Pixel", "holder": live, "retryable": true }),
            ),
            (
                "stale",
                LeaseHeld,
                json!({ "avd": "Pixel", "holder": stale, "retryable": true }),
            ),
            (
                "live phone",
                LeaseHeld,
                json!({ "phone": "R5", "holder": live, "retryable": true }),
            ),
            (
                "stale phone",
                LeaseHeld,
                json!({ "phone": "R5", "holder": stale, "retryable": true }),
            ),
            (
                "in between",
                LeaseHeld,
                json!({ "avd": "Pixel", "retryable": true }),
            ),
            ("recover, live", LeaseHeld, left("LEASE_HELD", "ready")),
            (
                "recover, stopping",
                LeaseHeld,
                left("LEASE_HELD", "stopping"),
            ),
            (
                "recover, reserved",
                LeaseReserved,
                left("LEASE_RESERVED", "booting"),
            ),
            (
                "recover, unknown",
                AdbQueryFailed,
                left("ADB_QUERY_FAILED", "ready"),
            ),
            (
                "recover, elsewhere",
                LeaseEndpointMismatch,
                left("LEASE_ENDPOINT_MISMATCH", "ready"),
            ),
            (
                "recover, not gone",
                LeaseNotGone,
                left("LEASE_NOT_GONE", "stopping"),
            ),
            (
                "recover, corrupt",
                LeaseCorruptRecord,
                left("LEASE_CORRUPT_RECORD", ""),
            ),
            ("running", LeaseRunningUnleased, avd.clone()),
            (
                "reclaiming",
                LeaseRunningUnleased,
                json!({ "avd": "Pixel", "reclaiming": true }),
            ),
            (
                "in between",
                LeaseRunningUnleased,
                json!({ "avd": "Pixel", "retryable": true }),
            ),
            (
                "",
                LeaseReserved,
                json!({ "avd": "Pixel", "retryable": true }),
            ),
            (
                "busy",
                LeaseNoneAvailable,
                json!({ "excluded": [], "retryable": true }),
            ),
            ("blocked", LeaseNoneAvailable, json!({ "excluded": [] })),
            ("", LeaseNoMatchingAvd, json!({})),
            ("", LeaseMaintenance, json!({})),
            ("", LeaseNotFound, lease.clone()),
            ("no record", LeaseNotFound, json!({})),
            ("during its boot", LeaseNotFound, booting.clone()),
            ("", LeaseExpired, lease.clone()),
            (
                "booting",
                LeaseNotReady,
                json!({ "lease": "0123abcd", "state": "booting" }),
            ),
            (
                "stopping",
                LeaseNotReady,
                json!({ "lease": "0123abcd", "state": "stopping" }),
            ),
            (
                "failed",
                LeaseNotReady,
                json!({ "lease": "0123abcd", "state": "failed" }),
            ),
            ("", LeaseMarkerFailed, booting.clone()),
            (
                "new",
                LeaseMarkerFailed,
                json!({ "serial": "emulator-5554" }),
            ),
            (
                "phone",
                LeaseWrongDevice,
                json!({ "lease": "0123abcd", "phone": "R5" }),
            ),
            (
                "another",
                LeaseWrongDevice,
                json!({ "lease": "0123abcd", "serial": "emulator-5554" }),
            ),
            ("taken over", LeaseWrongDevice, lease.clone()),
            (
                "gone",
                LeaseWrongDevice,
                json!({ "lease": "0123abcd", "avd": "Pixel", "avdGone": true }),
            ),
            ("", LeaseMarkerMismatch, lease.clone()),
            (
                "",
                LeaseRebooted,
                json!({ "lease": "0123abcd", "avd": "Pixel" }),
            ),
            ("own", LeaseBootUnconfirmed, lease.clone()),
            ("own boot", LeaseBootUnconfirmed, booting.clone()),
            (
                "previous",
                LeaseBootUnconfirmed,
                json!({ "avd": "Pixel", "recover": true }),
            ),
            (
                "new",
                LeaseBootUnconfirmed,
                json!({ "serial": "emulator-5554" }),
            ),
            (
                "kept",
                EmulatorBootTimeout,
                mine(json!({ "leaseKept": true })),
            ),
            (
                "not kept",
                EmulatorBootTimeout,
                mine(json!({ "leaseKept": false })),
            ),
            (
                "record left",
                EmulatorBootTimeout,
                mine(json!({ "leaseKept": true, "recover": true })),
            ),
            (
                "record left",
                EmulatorStartFailed,
                mine(json!({ "recover": true, "exited": true, "leaseKept": true })),
            ),
            (
                "kept",
                EmulatorStartFailed,
                mine(json!({ "exited": true, "leaseKept": true })),
            ),
            (
                "not kept",
                EmulatorStartFailed,
                mine(json!({ "exited": true, "leaseKept": false })),
            ),
            ("no lease", EmulatorBootTimeout, avd.clone()),
            ("", EmulatorAlreadyRunning, avd.clone()),
            (
                "in between",
                EmulatorAlreadyRunning,
                json!({ "avd": "Pixel", "retryable": true }),
            ),
            ("", EmulatorNotFound, avd.clone()),
            ("", AndroidAvdAlreadyExists, avd.clone()),
            ("", AndroidAvdCreateFailed, avd.clone()),
            ("", AndroidCatalogQueryFailed, json!({})),
            (
                "tools",
                AndroidSdkToolMissing,
                json!({ "tool": "avdmanager" }),
            ),
            (
                "",
                AndroidSystemImageInstallFailed,
                json!({ "license": false }),
            ),
            (
                "license",
                AndroidSystemImageInstallFailed,
                json!({ "license": true }),
            ),
            ("unknown", Canceled, json!({ "outcome": "unknown" })),
            ("unknown", InstallFailed, json!({ "outcome": "unknown" })),
            ("", NoForegroundApp, json!({})),
            ("", ApkInvalid, json!({ "file": "/a.apk" })),
            ("", ApkNotLaunchable, json!({})),
            (
                "newer",
                InstallFailed,
                json!({ "reason": "INSTALL_FAILED_VERSION_DOWNGRADE" }),
            ),
            (
                "another reason",
                InstallFailed,
                json!({ "reason": "INSTALL_FAILED_X" }),
            ),
            ("", AppActionFailed, json!({ "step": "start" })),
            ("", OpenFailed, json!({})),
            ("", LogcatFailed, json!({})),
            ("", AppNotInstalled, json!({ "package": "com.a" })),
            ("following", DeviceReplaced, json!({ "serial": "A" })),
            ("", DeviceSettingFailed, json!({ "step": "set" })),
            (
                "unsupported",
                DeviceSettingFailed,
                json!({ "step": "unsupported" }),
            ),
            ("verify", DeviceSettingFailed, json!({ "step": "verify" })),
            ("refresh", DeviceSettingFailed, json!({ "step": "refresh" })),
            ("", DroidsimNotSetUp, json!({})),
            ("", DroidsimAlreadyOpen, json!({ "instance": "x" })),
            ("", DroidsimFailed, json!({ "step": "quit" })),
            ("app", DroidsimFailed, json!({ "step": "app" })),
            ("adbd", DroidsimFailed, json!({ "step": "adbd" })),
            ("", HeadUnitNotInstalled, json!({})),
            ("no SDK", HeadUnitNotInstalled, json!({ "hasSdk": false })),
            ("failed", HeadUnitNotInstalled, json!({ "license": false })),
            ("license", HeadUnitNotInstalled, json!({ "license": true })),
            ("", HeadUnitProtectionMissing, json!({})),
            ("", HeadUnitFailed, json!({})),
            ("tunnel", HeadUnitFailed, json!({ "step": "tunnel" })),
            ("open", HeadUnitFailed, json!({ "step": "open" })),
            ("", AvdFolderShared, avd.clone()),
            ("", EmulatorDeleteFailed, avd.clone()),
            ("left", EmulatorDeleteFailed, json!({ "notPutBack": ["x"] })),
            (
                "made",
                AndroidAvdCreateFailed,
                json!({ "avd": "Pixel", "made": true }),
            ),
            (
                "deleted",
                EmulatorAlreadyRunning,
                json!({ "avd": "Pixel", "deleted": true }),
            ),
            (
                "folder",
                LeaseReserved,
                json!({ "avd": "Pixel", "path": "/avds/P.avd" }),
            ),
            ("tools", Timeout, json!({ "tool": "avdmanager" })),
            ("", SystemImageNotInstalled, json!({})),
            ("", EmulatorNotRunning, avd.clone()),
            (
                "in between",
                EmulatorNotRunning,
                json!({ "avd": "Pixel", "retryable": true }),
            ),
            ("", EmulatorSetupFailed, avd.clone()),
            ("", EmulatorStopFailed, avd.clone()),
            ("", EmulatorUnknownAvd, json!({ "serial": "emulator-5554" })),
            ("no lease", Canceled, json!({ "avd": "Pixel", "log": "/l" })),
            ("own", LeaseNotGone, mine(json!({ "recover": true }))),
            (
                "reclaiming",
                LeaseNotGone,
                json!({ "avd": "Pixel", "recover": true }),
            ),
            (
                "own",
                LeasePortBusy,
                json!({ "lease": "0123abcd", "port": 5554, "retryable": true }),
            ),
            (
                "asked for",
                LeasePortBusy,
                json!({ "port": 5554, "retryable": true }),
            ),
            ("all", LeasePortBusy, json!({ "retryable": true })),
            (
                "",
                PhoneOnHold,
                json!({ "phone": "R5", "note": "SENTINEL", "endedLease": HOLDER }),
            ),
            (
                "",
                PhoneNotConnected,
                json!({ "phone": "R5", "unreadable": [] }),
            ),
            (
                "ambiguous",
                PhoneUnidentified,
                json!({ "phones": ["R5", "R6"] }),
            ),
            (
                "no serial",
                PhoneUnidentified,
                json!({ "transports": ["R5"] }),
            ),
            ("", AdbQueryFailed, json!({})),
            ("", LeaseLockTimeout, json!({ "holders": "SENTINEL" })),
            ("changing", LeaseLockTimeout, json!({ "retryable": true })),
            ("", LeaseStoreError, json!({ "path": "/l" })),
            ("", LeaseUnsupportedPlatform, json!({})),
            ("", LeasesNotReady, json!({})),
            (
                "",
                LeaseEndpointMismatch,
                json!({ "recorded": "tcp:127.0.0.1:5038" }),
            ),
            (
                "",
                LeaseRemoteEndpoint,
                json!({ "source": "ADB_SERVER_SOCKET" }),
            ),
            ("", LeaseCorruptRecord, json!({ "file": "/f" })),
            (
                "",
                LeaseConflictingRecords,
                json!({ "avd": "Pixel", "files": [] }),
            ),
            ("", AndroidSdkToolMissing, json!({ "searched": [] })),
            (
                "booting",
                Canceled,
                json!({ "lease": "0123abcd", "log": "/l", "leaseKept": true }),
            ),
        ]
    }

    pub(super) fn error(code: Code, details: &Value) -> Error {
        let mut error = Error::new(code, "It failed.");
        error.details = details.as_object().unwrap().clone();
        error
    }

    fn lease_command(line: &str) -> Lease {
        match Cli::try_parse_from(line.split(' ')) {
            Ok(Cli {
                command: Command::Lease(command),
            }) => command,
            Ok(_) => panic!("not about leases: {line}"),
            Err(error) => panic!("{line}: {error}"),
        }
    }

    /// Every hint about leases, with the situation it is for.
    fn all() -> Vec<(String, String)> {
        let mut all = Vec::new();
        for (kind, code, details) in errors() {
            let name = format!("{code:?} {kind}").trim_end().to_owned();
            let hint = for_error(&error(code, &details));
            all.push((name.clone(), hint.unwrap_or_else(|| panic!("{name}"))));
        }
        let emulator = json!({ "lease": "0123abcd", "serial": "emulator-5554" });
        let phone = json!({ "lease": "0123abcd", "serial": "192.168.1.5:5555", "phone": "R5" });
        let ending = json!({ "lease": "0123abcd", "expiresInSeconds": 120 });
        for (line, data) in [
            ("adbuddy lease acquire --purpose P", &emulator),
            ("adbuddy lease acquire --purpose P --phone R5", &phone),
            ("adbuddy lease restart --lease 0123abcd", &emulator),
            ("adbuddy lease check --lease 0123abcd", &ending),
        ] {
            let hint = for_lease(&lease_command(line), data);
            all.push((line.into(), hint.unwrap()));
        }
        all
    }

    fn commands(hint: &str) -> impl Iterator<Item = &str> {
        hint.split('`').skip(1).step_by(2)
    }

    #[test]
    fn any_error_after_a_lease_was_made_leads_to_it() {
        let booting = json!({ "lease": "0123abcd", "log": "/l" });
        for code in [
            Code::AdbInvalid,
            Code::AdbNotFound,
            Code::AdbQueryFailed,
            Code::Canceled,
            Code::EmulatorStartFailed,
            Code::LeaseConflictingRecords,
            Code::LeaseCorruptRecord,
            Code::LeaseLockTimeout,
            Code::LeaseMaintenance,
            Code::LeaseStoreError,
        ] {
            let hint = for_error(&error(code, &booting)).unwrap();
            let end = "adbuddy lease release --lease 0123abcd --stop";
            assert!(hint.contains(end), "{code:?}: {hint}");
        }
    }

    #[test]
    fn a_hint_names_who_has_the_lock_only_if_that_is_known() {
        let hint = |details: Value| for_error(&error(Code::LeaseLockTimeout, &details)).unwrap();
        assert!(hint(json!({ "holders": "x" })).contains("details.holders"));
        for details in [json!({ "retryable": true }), json!({ "holders": null })] {
            assert!(!hint(details).contains("holders"));
        }
    }

    #[test]
    fn a_hint_names_only_commands_that_work() {
        for (name, hint) in all() {
            assert!(!hint.contains("  "), "{name}: {hint}");
            for command in commands(&hint) {
                let line = command.replace("--lease ID", "--lease 0123abcd");
                let parsed = Cli::try_parse_from(line.split(' '));
                assert!(parsed.is_ok(), "{line}: {:?}", parsed.err());
            }
        }
    }

    #[test]
    fn what_can_take_someone_elses_work_is_named_only_where_it_may_be_needed() {
        let names = |text: &str| -> BTreeSet<String> {
            let hints = all().into_iter().filter(|(_, hint)| hint.contains(text));
            hints.map(|(name, _)| name).collect()
        };
        let set = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
        assert_eq!(
            names("--reclaim"),
            set(&[
                "LeaseHeld stale",
                "LeaseHeld stale phone",
                "LeaseRunningUnleased reclaiming",
            ])
        );
        assert_eq!(
            names("--take-running"),
            set(&[
                "LeaseRebooted",
                "LeaseRunningUnleased reclaiming",
                "LeaseRunningUnleased running",
            ])
        );
        assert_eq!(
            names("lease recover"),
            set(&[
                "EmulatorBootTimeout record left",
                "EmulatorStartFailed record left",
                "LeaseBootUnconfirmed previous",
                "LeaseConflictingRecords",
                "LeaseHeld stale",
                "LeaseNotGone own",
                "LeaseNotGone reclaiming",
                "LeaseReserved",
            ])
        );
        for never in [
            "adbuddy lease maintenance",
            "adbuddy lease hold",
            "adbuddy lease unhold",
        ] {
            assert_eq!(names(never), BTreeSet::new());
        }
    }

    #[test]
    fn a_hint_repeats_nothing_of_another_holder_and_no_odd_names() {
        for (name, hint) in all() {
            assert!(
                !hint.contains("SENTINEL") && !hint.contains(HOLDER),
                "{name}"
            );
        }
        for (_, code, mut details) in errors() {
            for name in ["lease", "avd", "serial", "phone"] {
                if let Some(value) = details.get_mut(name) {
                    *value = "x`; rm -rf ~ #".into();
                }
            }
            let hint = for_error(&error(code, &details)).unwrap();
            assert!(!hint.contains("rm -rf"), "{hint}");
        }
        let odd = for_error(&error(Code::LeaseExpired, &json!({ "lease": "0123" })));
        assert!(odd.unwrap().contains("--lease ID`"));
    }

    #[test]
    fn a_hint_to_try_again_says_what_to_do_if_that_fails() {
        for (name, hint) in all() {
            let hint = hint.to_lowercase();
            let again = ["retry", "once", "try again", "wait "];
            if again.iter().any(|word| hint.contains(word)) {
                assert!(
                    hint.contains("if ") || hint.contains("then run"),
                    "{name}: {hint}"
                );
            }
        }
    }

    #[test]
    fn says_nothing_where_nothing_can_go_wrong() {
        let long = json!({ "lease": "0123abcd", "expiresInSeconds": 900 });
        for line in [
            "adbuddy lease check --lease 0123abcd",
            "adbuddy lease renew --lease 0123abcd",
            "adbuddy lease release --lease 0123abcd",
            "adbuddy lease status",
        ] {
            assert_eq!(for_lease(&lease_command(line), &long), None, "{line}");
        }
        let failed = error(Code::EmulatorStartFailed, &json!({ "errno": 2 }));
        assert_eq!(for_error(&failed), None);
    }
}
