//! Finds the Android SDK's programs.

use std::path::{Path, PathBuf};

use crate::adb::{AdbSource as Source, Choice, absolute, is_program};
use crate::host::{Host, is_blank};
use crate::{Code, Error, Result};

/// The `emulator` that starts AVDs, of the SDK the caller chose or else the first found.
pub fn emulator(choice: &Choice, host: &Host) -> Result<PathBuf> {
    const EMULATOR: &str = "emulator/emulator";
    if choice
        .sdk
        .as_ref()
        .is_some_and(|sdk| is_blank(sdk.as_os_str()))
    {
        return Err(Error::new(Code::AdbInvalid, "--sdk is blank."));
    }
    let candidates = match &choice.sdk {
        Some(sdk) => vec![(sdk.join(EMULATOR), Source::SdkOption)],
        None => {
            let sdk = choice.adb.as_deref().and_then(|adb| adb.parent()?.parent());
            let beside_adb = sdk.map(|sdk| (sdk.join(EMULATOR), Source::AdbOption));
            beside_adb
                .into_iter()
                .chain(candidates(EMULATOR, host))
                .collect()
        }
    };
    let found = candidates.iter().find(|(path, _)| is_program(path));
    found.map(|(path, _)| absolute(path)).ok_or_else(|| {
        Error::new(
            Code::AndroidSdkToolMissing,
            "Could not find the Android emulator.",
        )
        .with("searched", searched(&candidates))
    })
}

/// Where a program may be, given where an SDK has it, in the order to try them.
pub(crate) fn candidates(in_sdk: &str, host: &Host) -> Vec<(PathBuf, Source)> {
    let mut candidates = Vec::new();
    for (name, source) in [
        ("ANDROID_HOME", Source::AndroidHome),
        ("ANDROID_SDK_ROOT", Source::AndroidSdkRoot),
    ] {
        if let Some(sdk) = host.var(name) {
            candidates.push((Path::new(sdk).join(in_sdk), source));
        }
    }
    if let (Some(path), Some(program)) = (host.var("PATH"), Path::new(in_sdk).file_name()) {
        candidates.extend(
            std::env::split_paths(path)
                // A relative entry would run whatever is in the current folder.
                .filter(|folder| folder.is_absolute())
                .map(|folder| (folder.join(program), Source::Path)),
        );
    }
    if let Some(home) = &host.home {
        for sdk in ["Library/Android/sdk", "Android/Sdk"] {
            candidates.push((home.join(sdk).join(in_sdk), Source::StandardLocation));
        }
    }
    candidates
}

pub(crate) fn searched(candidates: &[(PathBuf, Source)]) -> Vec<String> {
    let paths = candidates.iter();
    paths
        .map(|(path, _)| path.to_string_lossy().into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn finds_the_emulator() {
        let folder = tempfile::tempdir().unwrap();
        let add = |sdk: &str| {
            let file = folder.path().join(sdk).join("emulator/emulator");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            symlink("/bin/sh", &file).unwrap();
            file
        };
        let mut host = Host::default();
        let find = |choice: &Choice, host: &Host| emulator(choice, host).unwrap();
        let error = emulator(&Choice::default(), &host).unwrap_err();
        assert_eq!(error.code, Code::AndroidSdkToolMissing);

        let standard = add("Library/Android/sdk");
        host.home = Some(folder.path().into());
        assert_eq!(find(&Choice::default(), &host), standard);
        let from_path = add("path");
        let entry = from_path.parent().unwrap().as_os_str().to_owned();
        host.vars.insert("PATH".into(), entry);
        assert_eq!(find(&Choice::default(), &host), from_path);
        let named = add("named");
        let sdk = folder.path().join("named");
        host.vars.insert("ANDROID_HOME".into(), sdk.into());
        assert_eq!(find(&Choice::default(), &host), named);
        // One that has none is passed over.
        let empty = folder.path().join("empty");
        host.vars
            .insert("ANDROID_HOME".into(), empty.clone().into());
        assert_eq!(find(&Choice::default(), &host), from_path);

        // An adb the caller chose says which SDK is meant, if it is in one.
        let beside = add("beside");
        let mut choice = Choice {
            adb: Some(folder.path().join("beside/platform-tools/adb")),
            ..Choice::default()
        };
        assert_eq!(find(&choice, &host), beside);
        choice.adb = Some("/opt/adb".into());
        assert_eq!(find(&choice, &host), from_path);

        // A choice is never replaced by another SDK.
        let chosen = add("chosen");
        let mut choice = Choice {
            sdk: Some(folder.path().join("chosen")),
            ..Choice::default()
        };
        assert_eq!(find(&choice, &host), chosen);
        choice.sdk = Some(empty);
        let error = emulator(&choice, &host).unwrap_err();
        assert_eq!(error.details["searched"].as_array().unwrap().len(), 1);
    }
}
