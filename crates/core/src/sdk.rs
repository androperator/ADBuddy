//! Finds the Android SDK's programs.

use std::path::{Path, PathBuf};

use crate::adb::{AdbSource as Source, Choice, absolute, is_program};
use crate::host::{Host, is_blank};
use crate::{Code, Error, Result};

/// The `emulator` that starts AVDs, of the SDK the caller chose or else the first found.
pub fn emulator(choice: &Choice, host: &Host) -> Result<PathBuf> {
    refuse_blank(choice)?;
    let places = |sdk: &Path| vec![sdk.join("emulator/emulator")];
    find("emulator", choice, host, &places).map_err(|candidates| {
        Error::new(
            Code::AndroidSdkToolMissing,
            "Could not find the Android emulator.",
        )
        .with("searched", searched(&candidates))
    })
}

/// A program of the SDK's command-line tools, such as `avdmanager`. It works on the SDK that
/// it is in.
pub fn command_line_tool(name: &str, choice: &Choice, host: &Host) -> Result<PathBuf> {
    refuse_blank(choice)?;
    let places = |sdk: &Path| {
        let folders = tool_folders(&sdk.join("cmdline-tools"));
        folders.iter().map(|it| it.join("bin").join(name)).collect()
    };
    find(name, choice, host, &places).map_err(|candidates| {
        Error::new(
            Code::AndroidSdkToolMissing,
            format!("Could not find {name} of the Android SDK Command-line Tools."),
        )
        .with("tool", name)
        .with("searched", searched(&candidates))
    })
}

/// A program of the SDK's build tools, from their newest version.
pub(crate) fn build_tool(name: &str, choice: &Choice, host: &Host) -> Result<PathBuf> {
    refuse_blank(choice)?;
    let places = |sdk: &Path| {
        let folders = tool_folders(&sdk.join("build-tools"));
        folders.iter().map(|it| it.join(name)).collect()
    };
    find(name, choice, host, &places).map_err(|candidates| {
        let message = format!("Could not find {name} of the Android SDK Build-Tools.");
        Error::new(Code::AndroidSdkToolMissing, message)
            .with("tool", name)
            .with("searched", searched(&candidates))
    })
}

/// A program that an SDK has at `place`, outside of its tools.
#[cfg(target_os = "macos")]
pub(crate) fn extra(place: &str, choice: &Choice, host: &Host) -> Result<PathBuf> {
    refuse_blank(choice)?;
    let name = place.rsplit('/').next().unwrap_or(place);
    let places = |sdk: &Path| vec![sdk.join(place)];
    find(name, choice, host, &places).map_err(|candidates| {
        Error::new(
            Code::AndroidSdkToolMissing,
            format!("Could not find {name}."),
        )
        .with("searched", searched(&candidates))
    })
}

/// As from a variable with nothing in it. It would run what is in the current folder.
pub(crate) fn refuse_blank(choice: &Choice) -> Result<()> {
    match &choice.sdk {
        Some(sdk) if is_blank(sdk.as_os_str()) => {
            Err(Error::new(Code::AdbInvalid, "--sdk is blank."))
        }
        _ => Ok(()),
    }
}

/// `latest` first, then from the highest version to the lowest.
fn tool_folders(parent: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(parent).into_iter().flatten().flatten();
    let mut versions: Vec<_> = entries
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let numbers = name.split(|c: char| !c.is_ascii_digit());
            let numbers: Vec<u64> = numbers.filter_map(|part| part.parse().ok()).collect();
            (name != "latest" && !numbers.is_empty()).then(|| (numbers, entry.path()))
        })
        .collect();
    versions.sort();
    let older = versions.into_iter().rev().map(|(_, path)| path);
    std::iter::once(parent.join("latest"))
        .chain(older)
        .collect()
}

/// Returns where it looked if there is none.
fn find(
    program: &str,
    choice: &Choice,
    host: &Host,
    places: &dyn Fn(&Path) -> Vec<PathBuf>,
) -> std::result::Result<PathBuf, Vec<(PathBuf, Source)>> {
    let in_sdk = |sdk: &Path, source| places(sdk).into_iter().map(move |path| (path, source));
    let candidates: Vec<_> = match &choice.sdk {
        Some(sdk) => in_sdk(sdk, Source::SdkOption).collect(),
        None => {
            let sdk = choice.adb.as_deref().and_then(|adb| adb.parent()?.parent());
            let beside_adb = sdk.map(|sdk| in_sdk(sdk, Source::AdbOption));
            beside_adb
                .into_iter()
                .flatten()
                .chain(candidates(program, host, places))
                .collect()
        }
    };
    match candidates.iter().find(|(path, _)| is_program(path)) {
        Some((path, _)) => Ok(absolute(path)),
        None => Err(candidates),
    }
}

/// Where a program may be, given where an SDK has it, in the order to try them.
pub(crate) fn candidates(
    program: &str,
    host: &Host,
    places: &dyn Fn(&Path) -> Vec<PathBuf>,
) -> Vec<(PathBuf, Source)> {
    let mut candidates = Vec::new();
    let mut add = |paths: Vec<PathBuf>, source| {
        candidates.extend(paths.into_iter().map(|path| (path, source)));
    };
    for (name, source) in [
        ("ANDROID_HOME", Source::AndroidHome),
        ("ANDROID_SDK_ROOT", Source::AndroidSdkRoot),
    ] {
        if let Some(sdk) = host.var(name) {
            add(places(Path::new(sdk)), source);
        }
    }
    if let Some(path) = host.var("PATH") {
        // A relative entry would run whatever is in the current folder.
        let folders = std::env::split_paths(path).filter(|folder| folder.is_absolute());
        add(folders.map(|it| it.join(program)).collect(), Source::Path);
    }
    if let Some(home) = &host.home {
        for sdk in ["Library/Android/sdk", "Android/Sdk"] {
            add(places(&home.join(sdk)), Source::StandardLocation);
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

    #[test]
    fn finds_the_newest_command_line_tools() {
        let folder = tempfile::tempdir().unwrap();
        let sdk = folder.path();
        let add = |version: &str| {
            let file = sdk
                .join("cmdline-tools")
                .join(version)
                .join("bin/avdmanager");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            symlink("/bin/sh", &file).unwrap();
            file
        };
        let host = Host::default();
        let choice = Choice {
            sdk: Some(sdk.into()),
            ..Choice::default()
        };
        let find = || command_line_tool("avdmanager", &choice, &host);
        let error = find().unwrap_err();
        assert_eq!(error.code, Code::AndroidSdkToolMissing);
        assert_eq!(error.details["tool"], "avdmanager");
        for version in ["9.0", "16.0", "8.0", "latest", "17.0"] {
            let added = add(version);
            let expected = match version {
                "8.0" => sdk.join("cmdline-tools/16.0/bin/avdmanager"),
                "17.0" => sdk.join("cmdline-tools/latest/bin/avdmanager"),
                _ => added,
            };
            assert_eq!(find().unwrap(), expected, "{version}");
        }
    }
}
