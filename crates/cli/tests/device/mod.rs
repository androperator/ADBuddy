//! What a device says about itself, and changing its settings.

use super::apps::{matches, phone_with, stopped_at};
use super::*;

/// A phone with Android 16.
const PHONE_SAYS: &str = r#"
getprop() { case "$1" in
  ro.build.version.release) echo 16;;
  ro.build.version.sdk) echo 36;;
  persist.sys.locale) echo en-AU;;
esac; }
wm() { case "$1" in
  size) printf 'Physical size: 1080x2424\n';;
  density) printf 'Physical density: 420\n';;
esac; }
dumpsys() { echo '  DisplayDeviceInfo{"Built-in Screen": uniqueId="local:1", 1080 x 2424, modeId 1, density 420, type INTERNAL, state ON}'; }
"#;

const FOLDABLE: &str = r#"
wm() { case "$1" in
  size) printf 'Physical size: 2076x2152\nOverride size: 1038x1076\n';;
  density) printf 'Physical density: 390\nOverride density: 195\n';;
esac; }
dumpsys() {
  echo '  DisplayDeviceInfo{"Outer": uniqueId="local:1", 1080 x 2364, modeId 2, density 390, type INTERNAL, state OFF}'
  echo '  DisplayDeviceInfo{"Inner": uniqueId="local:0", 2076 x 2152, modeId 1, density 390, type INTERNAL, state ON}'
}
"#;

#[test]
fn shows_what_a_device_is() {
    let show = ["device", "show"];
    let fixture = phone_with("", PHONE_SAYS);
    matches(&fixture, "device.json", &mut fixture.using(&show));
    let foldable = phone_with("", &format!("{PHONE_SAYS}{FOLDABLE}"));
    matches(
        &foldable,
        "device-foldable.json",
        &mut foldable.using(&show),
    );

    // Older phones have no language of their own until somebody chooses one.
    let other =
        "getprop() { case \"$1\" in ro.build*) echo 9;; ro.product.locale) echo de-DE;; esac; }";
    let fixture = phone_with("", other);
    assert_eq!(fixture.does(&show).data()["language"], "de-DE");
}

#[test]
fn shows_what_it_can_and_needs_only_the_version() {
    let show = ["device", "show"];
    for rest in [
        "wm() { return 1; }; dumpsys() { return 1; }",
        "wm() { echo nonsense; }; dumpsys() { echo 'DisplayDeviceInfo{?, type INTERNAL, }'; }",
        "wm() { :; }; dumpsys() { :; }",
    ] {
        let version = "getprop() { case \"$1\" in ro.build*) echo 36;; esac; }";
        let reply = phone_with("", &format!("{version}\n{rest}")).does(&show);
        let data = reply.data();
        assert_eq!(data["androidVersion"], "36");
        assert_eq!(data["apiLevel"], 36);
        for name in ["language", "screen"] {
            assert_eq!(data[name], Value::Null, "{rest}");
        }
        assert_eq!(data["internalDisplays"], json!([]), "{rest}");
    }
    for getprop in ["return 1", ":", "echo Baklava"] {
        let fixture = phone_with("", &format!("getprop() {{ {getprop}; }}"));
        fixture.does(&show).error("ADB_FAILED");
    }
    let gone = phone_with("echo 'adb: device offline' >&2; exit 1", "");
    gone.does(&show).error("DEVICE_NOT_READY");
}

#[test]
fn one_answer_that_never_comes_does_not_cost_the_others() {
    let hangs = "wm() { exec sleep 60; }";
    let fixture = phone_with("", &format!("{PHONE_SAYS}\n{hangs}"));
    let reply = fixture.does(&["device", "show"]);
    assert_eq!(reply.data()["language"], "en-AU");
    assert_eq!(reply.data()["screen"], Value::Null);

    let hangs = "wm() { echo here >\"$folder/waiting\"; exec sleep 60; }";
    let fixture = phone_with("", &format!("{PHONE_SAYS}\n{hangs}"));
    stopped_at(&fixture, &["device", "show"], "waiting").error("CANCELED");
}

#[test]
fn shows_droidsim_as_its_window_is() {
    const UNIT: &str =
        "emulator-5584 device product:x model:droidsim device:droidsim transport_id:5";
    let version =
        "case \"$*\" in *instance) echo adbuddy-com.example-tablet;; *release|*sdk) echo 36;;
*) echo \"asked for $*\" >>\"$folder/other\"; echo 'Physical size: 1x1';; esac";
    let shown = |scenario: &str| {
        let fixture = Fixture::listing(&[UNIT], version);
        fixture.link("android-cli", ".android/bin/android-cli");
        fixture.link("android-cli", ".android/cli/packs/1.2/apksim/bin/apksim");
        fixture.write("droidsim", scenario);
        let reply = fixture.does(&["device", "show"]);
        assert_eq!(fixture.lines("other"), Vec::<String>::new());
        reply.data().clone()
    };
    let window = "[ \"$*\" = 'apksim -- ctl adbuddy-com.example-tablet display' ] || exit 9
echo '{\"width\": 2560, \"height\": 1600, \"rotation\": 0, \"densityDpi\": 320, \"scale\": null}'";
    let data = shown(window);
    assert_eq!(data["device"]["kind"], "droidsim");
    let screen = json!({
        "width": 2560, "height": 1600, "density": 320,
        "physicalWidth": 2560, "physicalHeight": 1600, "isOverridden": false,
    });
    assert_eq!(data["screen"], screen);
    // Its window is closed, or it says something else.
    for scenario in ["exit 3", "echo hello"] {
        let data = shown(scenario);
        assert_eq!(data["screen"], Value::Null);
        assert_eq!(data["apiLevel"], 36);
    }
}

// Settings

/// A device that keeps its navigation in a file, and says what Android 16 says.
const SETTINGS: &str = r#"
gestural=com.android.internal.systemui.navbar.gestural
threebutton=com.android.internal.systemui.navbar.threebutton
cmd() { case "$*" in
  "uimode night "*) echo "Night mode: $3";;
  "overlay list --user current")
    now=$(cat "$folder/navigation" 2>/dev/null)
    echo android; echo "--- $gestural.narrow"
    for one in $gestural $threebutton; do
      [ "$one" = "${now:-$gestural}" ] && echo "[x] $one" || echo "[ ] $one"
    done;;
  "overlay enable-exclusive --user current --category "*) echo "$6" >"$folder/navigation";;
  *) return 9;;
esac; }
dumpsys() { echo "  mNightMode=1 (no) mComputedNightMode=false"; }
setprop() { echo "$1=$2" >>"$folder/properties"; }
service() { [ "$*" = 'call activity 1599295570' ] && echo 'Result: Parcel(NULL)'; }
"#;

fn set(fixture: &Fixture, setting: &str, value: &str) -> Reply {
    fixture.does(&["device", "set", setting, value])
}

#[test]
fn changes_settings() {
    let shell = "-t 7 shell ";
    let night = |value| vec![format!("{shell}cmd uimode night {value}")];
    let navbar = |kind: &str| {
        let overlay = format!("com.android.internal.systemui.navbar.{kind}");
        vec![
            format!("{shell}cmd overlay list --user current"),
            format!("{shell}cmd overlay enable-exclusive --user current --category {overlay}"),
            format!("{shell}cmd overlay list --user current"),
        ]
    };
    let property = |text: &str| {
        let told = format!("{shell}service call activity 1599295570");
        vec![format!("{shell}setprop {text}"), told]
    };
    for (setting, value, becomes, calls) in [
        ("dark-theme", "on", "on", night("yes")),
        ("dark-theme", "off", "off", night("no")),
        ("dark-theme", "toggle", "on", night("yes")),
        ("navigation", "gestures", "gestures", navbar("gestural")),
        ("navigation", "buttons", "buttons", navbar("threebutton")),
        ("layout-bounds", "on", "on", property("debug.layout true")),
        (
            "layout-bounds",
            "off",
            "off",
            property("debug.layout false"),
        ),
        (
            "gpu-bars",
            "on",
            "on",
            property("debug.hwui.profile visual_bars"),
        ),
        (
            "gpu-bars",
            "off",
            "off",
            property("debug.hwui.profile false"),
        ),
    ] {
        let fixture = phone_with("", SETTINGS);
        let reply = set(&fixture, setting, value);
        assert_eq!(reply.data()["setting"], setting);
        assert_eq!(reply.data()["value"], becomes, "{setting} {value}");
        // Without `dumpsys`, which is only looking.
        assert_eq!(fixture.changes(), calls, "{setting} {value}");
    }
    let dark = format!("{SETTINGS}\ndumpsys() {{ echo ' mComputedNightMode=true'; }}");
    let fixture = phone_with("", &dark);
    let toggle = ["device", "set", "dark-theme", "toggle"];
    matches(&fixture, "device-set.json", &mut fixture.using(&toggle));

    let fixture = phone_with("", "");
    let reply = fixture.does(&["device", "open-settings"]);
    assert_eq!(reply.data()["device"]["serial"], "PHONE1");
    let opened = ["start", "-W", "-a", "android.settings.SETTINGS"];
    assert_eq!(fixture.lines("am"), opened);
    let refuses = phone_with("", "am() { echo 'Error: Activity not started'; }");
    refuses
        .does(&["device", "open-settings"])
        .error("OPEN_FAILED");
}

/// Any program on the device can print a warning first, and so can adb.
#[test]
fn a_warning_is_no_failure() {
    let noise = "noise() { echo 'WARNING: linker: x has text relocations' >&2; }";
    let noisy = "
setprop() { noise; }
service() { noise; echo 'Result: Parcel(NULL)'; }
cmd() { noise; case \"$1 $2\" in
  uimode*) echo \"Night mode: $3\";;
  *list) echo \"[x] $threebutton\";;
esac; }";
    let adb = "echo '* daemon started successfully' >&2";
    for (setting, value) in [
        ("dark-theme", "on"),
        ("navigation", "buttons"),
        ("layout-bounds", "on"),
        ("gpu-bars", "off"),
    ] {
        let fixture = phone_with(adb, &format!("{SETTINGS}\n{noise}\n{noisy}"));
        assert_eq!(set(&fixture, setting, value).data()["value"], value);
    }
}

#[test]
fn says_which_step_of_a_setting_failed() {
    // Android says it like this, with 64 and 32 bits; that is no failure.
    for status in ["0xffffffffffffffb6", "0xffffffb6"] {
        let answer = format!(
            "service() {{ echo 'Result: Parcel(Error: {status} \"Not a data message\")'; }}"
        );
        let fixture = phone_with("", &format!("{SETTINGS}\n{answer}"));
        set(&fixture, "gpu-bars", "on").data();
    }

    let unknown = Value::Null;
    for (device, setting, value, step, changed, calls) in [
        (
            "dumpsys() { return 1; }",
            "dark-theme",
            "toggle",
            "read",
            json!(false),
            0,
        ),
        (
            "dumpsys() { echo mNightMode; }",
            "dark-theme",
            "toggle",
            "read",
            json!(false),
            0,
        ),
        (
            "cmd() { return 1; }",
            "dark-theme",
            "on",
            "set",
            unknown.clone(),
            1,
        ),
        // Android 7, Android 6, and Android 10 before it is set up.
        (
            "cmd() { echo 'No shell command implementation.' >&2; }",
            "dark-theme",
            "toggle",
            "set",
            json!(false),
            1,
        ),
        (
            "cmd() { echo '/system/bin/sh: cmd: not found'; }",
            "dark-theme",
            "on",
            "set",
            json!(false),
            1,
        ),
        (
            "cmd() { echo 'Night mode: no'; }",
            "dark-theme",
            "on",
            "set",
            unknown.clone(),
            1,
        ),
        (
            "setprop() { echo \"Failed to set property 'x' to '1'.\" >&2; return 1; }",
            "gpu-bars",
            "on",
            "set",
            json!(false),
            1,
        ),
        (
            "cmd() { return 1; }",
            "navigation",
            "buttons",
            "read",
            json!(false),
            1,
        ),
        (
            "cmd() { :; }",
            "navigation",
            "buttons",
            "unsupported",
            json!(false),
            1,
        ),
        (
            "cmd() { case \"$2\" in list) echo \"[ ] $threebutton\";; *) return 1;; esac; }",
            "navigation",
            "buttons",
            "set",
            unknown.clone(),
            2,
        ),
        (
            "cmd() { case \"$2\" in list) [ ! -e \"$folder/set\" ] || return 1; echo \"[ ] $threebutton\";; *) touch \"$folder/set\";; esac; }",
            "navigation",
            "buttons",
            "verify",
            unknown.clone(),
            3,
        ),
        (
            "cmd() { case \"$2\" in list) echo \"[ ] $threebutton\";; esac; }",
            "navigation",
            "buttons",
            "verify",
            unknown.clone(),
            3,
        ),
        (
            "setprop() { return 1; }",
            "layout-bounds",
            "on",
            "set",
            unknown.clone(),
            1,
        ),
        (
            "service() { return 1; }",
            "layout-bounds",
            "on",
            "refresh",
            json!(true),
            2,
        ),
        (
            "service() { echo 'Result: Parcel(1)'; }",
            "gpu-bars",
            "off",
            "refresh",
            json!(true),
            2,
        ),
    ] {
        let fixture = phone_with("", &format!("{SETTINGS}\n{device}"));
        let reply = set(&fixture, setting, value);
        let details = &reply.error("DEVICE_SETTING_FAILED")["details"];
        assert_eq!(details["setting"], setting, "{device}");
        assert_eq!(details["step"], step, "{device}");
        assert_eq!(details["changed"], changed, "{device}");
        assert_eq!(fixture.changes().len(), calls, "{device}");
    }
    let fixture = phone_with("", &format!("{SETTINGS}\nservice() {{ return 1; }}"));
    let bounds = ["device", "set", "layout-bounds", "on"];
    matches(
        &fixture,
        "device-set-failed.json",
        &mut fixture.using(&bounds),
    );
}

#[test]
fn says_what_an_interrupted_setting_may_have_done() {
    let bounds = &["device", "set", "layout-bounds", "on"][..];
    let buttons = &["device", "set", "navigation", "buttons"];
    // The second time that it is asked for the list.
    let look = |what: &str| {
        format!(
            "cmd() {{ case \"$2\" in list) [ ! -e \"$folder/set\" ] || {{ {what}; }}; echo \"[ ] $threebutton\";; \
             *) touch \"$folder/set\";; esac; }}"
        )
    };
    let function = |name: &str, what: &str| format!("{name}() {{ {what}; }}");
    let waits = "echo here >\"$folder/waiting\"; exec sleep 60";
    for (args, device, broken, step, changed) in [
        (
            bounds,
            function("setprop", waits),
            function("setprop", "exit 0"),
            "set",
            Value::Null,
        ),
        (
            bounds,
            function("service", waits),
            function("service", "exit 255"),
            "refresh",
            json!(true),
        ),
        (
            buttons,
            look(waits),
            look("exit 255"),
            "verify",
            Value::Null,
        ),
    ] {
        let fixture = phone_with("", &format!("{SETTINGS}\n{device}"));
        let canceled = stopped_at(&fixture, args, "waiting");
        let fixture = phone_with("", &format!("{SETTINGS}\n{broken}"));
        let cut_off = fixture.does(args);
        // To look at a setting changes nothing, so adb's own status is enough there.
        let code = if step == "verify" {
            "DEVICE_SETTING_FAILED"
        } else {
            "DEVICE_NOT_READY"
        };
        for error in [canceled.error("CANCELED"), cut_off.error(code)] {
            assert_eq!(error["details"]["step"], step);
            assert_eq!(error["details"]["changed"], changed);
            assert_eq!(error["details"]["outcome"], "unknown", "{error}");
            let hint = error["hint"].as_str().unwrap();
            assert!(hint.contains("may have been done"), "{hint}");
        }
    }
}

#[test]
fn refuses_devices_without_settings() {
    let fixture = Fixture::listing(&CONTRACT_DEVICES, CONTRACT_IDENTITIES);
    for args in [
        &["device", "set", "dark-theme", "on"][..],
        &["device", "open-settings"],
    ] {
        let args = [args, &["--device", "emulator-5560"]].concat();
        fixture.does(&args).error("UNSUPPORTED_DEVICE");
    }
    for args in [
        &["device"][..],
        &["device", "set"],
        &["device", "set", "dark-theme"],
        &["device", "set", "dark-theme", "auto"],
        &["device", "set", "navigation", "toggle"],
        &["device", "set", "layout-bounds", "toggle"],
    ] {
        let reply = fixture.does(args);
        assert_eq!(reply.exit, Some(2), "{args:?}");
    }
}
