//! Makes and deletes AVDs with stand-ins for the SDK's tools, as on a computer without leases.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, Choice, Session};
use adbuddy_core::avd_files::NewAvd;
use adbuddy_core::avds::{self, Avd};
use adbuddy_core::catalog::{self, Installed, Tools};
use adbuddy_core::emulator;
use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use adbuddy_core::{Code, Error, Result};

const IMAGE: &str = "system-images;android-36;default;arm64-v8a";

struct Fixture {
    _folder: tempfile::TempDir,
    sdk: PathBuf,
    home: PathBuf,
    host: Host,
    choice: Choice,
    cancel: Cancel,
}

impl Fixture {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let sdk = folder.path().canonicalize().unwrap();
        let bin = sdk.join("cmdline-tools/latest/bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(sdk.join(IMAGE.replace(';', "/"))).unwrap();
        let real = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        symlink(real.join("adb"), sdk.join("adb")).unwrap();
        for tool in ["avdmanager", "sdkmanager"] {
            symlink(real.join(tool), bin.join(tool)).unwrap();
        }
        let home = sdk.join("avd");
        let mut host = Host::default();
        host.vars
            .insert("ANDROID_AVD_HOME".into(), home.clone().into());
        host.vars.insert("ANDROID_HOME".into(), sdk.clone().into());
        Self {
            choice: Choice {
                adb: Some(sdk.join("adb")),
                ..Choice::default()
            },
            _folder: folder,
            sdk,
            home,
            host,
            cancel: Cancel::new().unwrap(),
        }
    }

    fn session(&self, seconds: u64) -> Session<'_> {
        Session {
            deadline: Instant::now() + Duration::from_secs(seconds),
            cancel: &self.cancel,
        }
    }

    fn tools(&self) -> Tools {
        Tools::locate(&self.choice, &self.host)
    }

    fn create(&self, new: &NewAvd, replace: bool) -> Result<Avd> {
        let adb = || Adb::locate(&self.choice, &self.host);
        let session = self.session(60);
        emulator::create(adb, &self.host, &self.tools(), new, replace, session)
    }

    fn delete(&self, name: &str) -> Result<bool> {
        let adb = Adb::locate(&self.choice, &self.host).unwrap();
        let deleted = emulator::delete(&adb, &self.host, name, self.session(60))?;
        assert_eq!(deleted.avd, name);
        Ok(deleted.deleted)
    }

    fn set(&self, name: &str, text: &str) {
        fs::write(self.sdk.join(name), text).unwrap();
    }

    fn calls(&self, tool: &str) -> usize {
        let calls = fs::read_to_string(self.sdk.join(format!("{tool}-calls")));
        calls.map_or(0, |calls| calls.lines().count())
    }

    fn files(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.home).into_iter().flatten();
        let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        let mut names: Vec<_> = names.collect();
        names.sort();
        names
    }
}

fn pixel() -> NewAvd {
    NewAvd {
        name: "Pixel".into(),
        image: IMAGE.into(),
        profile: "pixel_9".into(),
        gigabytes: 12,
    }
}

#[track_caller]
fn fails<T: std::fmt::Debug>(result: Result<T>, code: Code) -> Error {
    let error = result.unwrap_err();
    assert_eq!(error.code, code, "{error:?}");
    error
}

#[test]
fn makes_and_deletes_an_avd() {
    let it = Fixture::new();
    // Nothing that is running matters to a new name, so adb is not asked.
    fs::remove_file(it.sdk.join("adb")).unwrap();
    let avd = it.create(&pixel(), false).unwrap();
    let folder = it.home.join("Pixel.avd");
    assert_eq!((avd.name.as_str(), &avd.path), ("Pixel", &folder));
    assert_eq!(avd.api_level.as_deref(), Some("36"));
    assert_eq!(avd.device_profile.as_deref(), Some("pixel_9"));
    assert_eq!(it.files(), ["Pixel.avd", "Pixel.ini"]);
    let config = fs::read_to_string(folder.join("config.ini")).unwrap();
    assert!(config.contains("disk.dataPartition.size=12G\n"), "{config}");

    // A second one of this name is refused without any work.
    let calls = it.calls("avdmanager");
    let error = fails(it.create(&pixel(), false), Code::AndroidAvdAlreadyExists);
    assert_eq!(error.details["avd"], "Pixel");
    assert_eq!(it.calls("avdmanager"), calls);

    let it = Fixture::new();
    it.create(&pixel(), false).unwrap();
    assert!(it.delete("Pixel").unwrap());
    assert_eq!(it.files(), [""; 0]);
    fails(it.delete("Pixel"), Code::EmulatorNotFound);
    fails(it.delete("../avd/Pixel"), Code::EmulatorNotFound);
}

#[test]
fn replaces_an_avd() {
    let it = Fixture::new();
    // There need not be one.
    it.create(&pixel(), true).unwrap();
    let folder = it.home.join("Pixel.avd");
    fs::write(folder.join("userdata.img"), "old").unwrap();
    let new = NewAvd {
        gigabytes: 20,
        ..pixel()
    };
    it.create(&new, true).unwrap();
    assert!(!folder.join("userdata.img").exists());
    let config = fs::read_to_string(folder.join("config.ini")).unwrap();
    assert!(config.contains("disk.dataPartition.size=20G\n"), "{config}");
    assert_eq!(it.files(), ["Pixel.avd", "Pixel.ini"]);
}

#[test]
fn leaves_an_avd_that_may_be_running() {
    let it = Fixture::new();
    it.create(&pixel(), false).unwrap();
    let data = it.home.join("Pixel.avd/userdata.img");
    fs::write(&data, "old").unwrap();
    it.set("running", "Pixel");
    for result in [it.create(&pixel(), true).map(|_| true), it.delete("Pixel")] {
        let error = fails(result, Code::EmulatorAlreadyRunning);
        assert_eq!(error.details["serial"], "emulator-5554");
    }
    // An emulator that does not say what it runs.
    it.set("mute", "");
    fails(it.delete("Pixel"), Code::EmulatorUnknownAvd);
    // Or it cannot be found out what is running.
    fs::remove_file(it.sdk.join("adb")).unwrap();
    fails(it.create(&pixel(), true), Code::AdbInvalid);
    assert_eq!(fs::read(&data).unwrap(), b"old");
    assert_eq!(it.files(), ["Pixel.avd", "Pixel.ini"]);

    let it = Fixture::new();
    it.create(&pixel(), false).unwrap();
    it.set("running", "Other");
    assert!(it.delete("Pixel").unwrap());

    // Another AVD uses the folder that would be this one's.
    let it = Fixture::new();
    it.create(&pixel(), false).unwrap();
    let other = NewAvd {
        name: "Other".into(),
        ..pixel()
    };
    it.create(&other, false).unwrap();
    let folder = |name: &str| it.home.join(format!("{name}.avd"));
    let moved = it.sdk.join("moved.avd");
    fs::rename(folder("Pixel"), &moved).unwrap();
    fs::rename(folder("Other"), folder("Pixel")).unwrap();
    for (name, folder) in [("Pixel", &moved), ("Other", &folder("Pixel"))] {
        let ini = format!("path={}\n", folder.display());
        fs::write(it.home.join(format!("{name}.ini")), ini).unwrap();
    }
    it.set("running", "Other");
    it.set("runs-from", "Pixel");
    fails(it.delete("Other"), Code::EmulatorAlreadyRunning);
    fails(it.delete("Pixel"), Code::AvdFolderShared);
    assert!(moved.join("config.ini").exists());
    assert!(it.home.join("Pixel.ini").exists());
    assert!(folder("Pixel").join("config.ini").exists());

    // It runs from the folder, which has lost its name.
    let it = Fixture::new();
    it.create(&pixel(), false).unwrap();
    fs::remove_file(it.home.join("Pixel.ini")).unwrap();
    it.set("running", "Other");
    it.set("runs-from", "Pixel");
    fails(it.create(&pixel(), true), Code::EmulatorAlreadyRunning);
    assert_eq!(it.files(), ["Pixel.avd"]);
}

#[test]
fn an_avd_is_found_from_any_folder() {
    let mut it = Fixture::new();
    let here = std::env::current_dir().unwrap();
    let up: PathBuf = here.components().skip(1).map(|_| "..").collect();
    let home = up.join(it.home.strip_prefix("/").unwrap());
    assert!(home.is_relative());
    it.host.vars.insert("ANDROID_AVD_HOME".into(), home.into());
    let avd = it.create(&pixel(), false).unwrap();
    assert!(avd.path.is_absolute(), "{avd:?}");
    let ini = fs::read_to_string(it.home.join("Pixel.ini")).unwrap();
    assert!(ini.contains("path=/"), "{ini}");
}

#[test]
fn says_why_an_avd_was_not_made() {
    let it = Fixture::new();
    let new = NewAvd {
        image: IMAGE.replace("36", "35"),
        ..pixel()
    };
    let error = fails(it.create(&new, false), Code::SystemImageNotInstalled);
    assert_eq!(error.details["image"], new.image);

    let new = NewAvd {
        profile: "nope".into(),
        ..pixel()
    };
    let error = fails(it.create(&new, false), Code::AndroidAvdCreateFailed);
    assert!(
        error
            .message
            .ends_with("No device found matching --device nope.")
    );

    it.set("does-nothing", "");
    fails(it.create(&pixel(), false), Code::AndroidAvdCreateFailed);

    fs::remove_dir_all(it.sdk.join("cmdline-tools")).unwrap();
    let error = fails(it.create(&pixel(), false), Code::AndroidSdkToolMissing);
    assert_eq!(error.details["tool"], "avdmanager");
    assert_eq!(it.files(), [""; 0]);
}

#[test]
fn canceling_leaves_nothing() {
    let it = Fixture::new();
    it.set("slow", "");
    std::thread::scope(|scope| {
        let creating = scope.spawn(|| it.create(&pixel(), false));
        while !it.sdk.join("is-slow").exists() {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(avds::list(&it.host).unwrap().avds, []);
        it.cancel.request();
        fails(creating.join().unwrap(), Code::Canceled);
    });
    assert_eq!(it.files(), [""; 0]);
}

#[test]
fn lists_and_installs_images() {
    let it = Fixture::new();
    let tools = it.tools();
    let profiles = catalog::profiles(&tools, it.session(60)).unwrap();
    assert_eq!(profiles[0].id, "pixel_9");
    let images = |only_installed| {
        let images = catalog::images(&tools, only_installed, it.session(60)).unwrap();
        let brief = images.into_iter().map(|image| (image.id, image.installed));
        brief.collect::<Vec<_>>()
    };
    let new = IMAGE.replace("36", "37");
    assert_eq!(images(true), [(IMAGE.to_owned(), true)]);
    let all = [(IMAGE.to_owned(), true), (new.clone(), false)];
    assert_eq!(images(false), all);

    let install = |image: &str, accept| catalog::install(&tools, image, accept, it.session(60));
    let calls = it.calls("sdkmanager");
    assert!(!install(IMAGE, false).unwrap().installed);
    assert_eq!(it.calls("sdkmanager"), calls + 1);

    // Nobody else says yes for the user, whether `sdkmanager` would ask or not.
    let code = Code::AndroidSystemImageInstallFailed;
    for is_new in [true, false] {
        if is_new {
            it.set("new-tools", "");
        }
        let calls = it.calls("sdkmanager");
        let error = fails(install(&new, false), code);
        assert_eq!(error.details["license"], true);
        assert!(!it.sdk.join("accepted").exists());
        assert_eq!(it.calls("sdkmanager"), calls + 1);
        if is_new {
            fs::remove_file(it.sdk.join("new-tools")).unwrap();
        }
    }
    it.set("offline", "");
    let error = fails(install(&new, true), code);
    assert_eq!(error.details["license"], false);
    assert!(error.message.ends_with("Failed to fetch URL"), "{error}");
    fs::remove_file(it.sdk.join("offline")).unwrap();
    let done = Installed {
        image: new.clone(),
        installed: true,
    };
    assert_eq!(install(&new, true).unwrap(), done);
    assert_eq!(images(true).len(), 2);

    // An SDK without any image, and tools that never ask.
    fs::remove_dir_all(it.sdk.join("system-images")).unwrap();
    fs::remove_file(it.sdk.join("accepted")).unwrap();
    it.set("new-tools", "");
    assert_eq!(images(true), []);
    assert_eq!(install(&new, true).unwrap(), done);
}
