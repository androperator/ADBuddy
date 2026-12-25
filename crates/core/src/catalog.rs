//! The SDK's system images and device profiles, as `sdkmanager` and `avdmanager` list them.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::adb::{Choice, Session};
use crate::host::Host;
use crate::process::{self, Ending, Limits, Output};
use crate::{Code, Error, Result, sdk};

const OUTPUT_LIMIT: usize = 16 * 1024 * 1024;
const LICENSES: Duration = Duration::from_secs(120);

/// The programs, or why there is none.
#[derive(Clone, Debug)]
pub struct Tools {
    avdmanager: Result<PathBuf>,
    sdkmanager: Result<PathBuf>,
    /// The Java they run with. Without one they look for it themselves.
    java_home: Option<PathBuf>,
    /// The SDK to work on, if that need not be the one that `sdkmanager` is in.
    root: Option<PathBuf>,
}

impl Tools {
    pub fn locate(choice: &Choice, host: &Host) -> Self {
        let find = |name| sdk::command_line_tool(name, choice, host);
        Self {
            avdmanager: find("avdmanager"),
            sdkmanager: find("sdkmanager"),
            java_home: java_home(host, Path::new("/Applications")),
            root: None,
        }
    }

    /// Has `sdkmanager` work on this SDK.
    #[cfg(target_os = "macos")]
    pub(crate) fn on(self, sdk: PathBuf) -> Self {
        Self {
            root: Some(sdk),
            ..self
        }
    }

    pub(crate) fn avdmanager(&self) -> Result<Command> {
        self.command(&self.avdmanager)
    }

    fn sdkmanager(&self) -> Result<Command> {
        let mut command = self.command(&self.sdkmanager)?;
        if let Some(sdk) = &self.root {
            let mut root = OsString::from("--sdk_root=");
            root.push(sdk);
            command.arg(root);
        }
        Ok(command)
    }

    fn command(&self, program: &Result<PathBuf>) -> Result<Command> {
        let mut command = Command::new(program.clone()?);
        if let Some(java) = &self.java_home {
            command.env("JAVA_HOME", java);
        }
        Ok(command)
    }
}

/// `JAVA_HOME`, or else the Java inside Android Studio, which many Macs have no other than.
fn java_home(host: &Host, applications: &Path) -> Option<PathBuf> {
    if let Some(named) = host.var("JAVA_HOME") {
        return Some(named.into());
    }
    let own = host.home.as_ref().map(|home| home.join("Applications"));
    [Some(applications.to_owned()), own]
        .into_iter()
        .flatten()
        .map(|folder| folder.join("Android Studio.app/Contents/jbr/Contents/Home"))
        .find(|java| java.join("bin/java").is_file())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub manufacturer: Option<String>,
    /// The kind of system image that it needs, if that is a special one.
    pub tag: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Image {
    /// Its SDK package, with semicolons.
    pub id: String,
    /// Text, because previews and minor versions are not whole numbers.
    pub api_level: String,
    pub tag: String,
    pub abi: String,
    pub description: String,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub available_version: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Installed {
    pub image: String,
    /// Whether it was this call that installed it.
    pub installed: bool,
}

pub fn is_image_id(id: &str) -> bool {
    let parts: Vec<_> = id.split(';').collect();
    let is_word = |part: &&str| {
        part.starts_with(|first: char| first.is_ascii_alphanumeric())
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
    };
    parts.len() == 4
        && parts[0] == "system-images"
        && parts[1].starts_with("android-")
        && parts.iter().all(is_word)
}

pub fn profiles(tools: &Tools, session: Session) -> Result<Vec<Profile>> {
    let mut command = tools.avdmanager()?;
    parse_profiles(&list(command.args(["list", "device"]), session)?)
}

/// The system images that are installed, and those that can be unless `only_installed`.
pub fn images(tools: &Tools, only_installed: bool, session: Session) -> Result<Vec<Image>> {
    let what = if only_installed {
        "--list_installed"
    } else {
        "--list"
    };
    let mut command = tools.sdkmanager()?;
    let output = list(command.arg(what), session)?;
    // Older ones leave out the heading too if nothing is installed.
    if only_installed && !output.contains("system-images") {
        return Ok(Vec::new());
    }
    let mut images = parse_images(&output)?;
    images.retain(|image| image.installed || !only_installed);
    Ok(images)
}

/// Downloads a system image unless it is there. `accept_licenses` is the user's word. Without
/// it nothing is downloaded: newer versions of `sdkmanager` accept the licenses of whatever
/// they install and do not ask, and older ones cannot say beforehand whether they would.
pub fn install(
    tools: &Tools,
    image: &str,
    accept_licenses: bool,
    session: Session,
) -> Result<Installed> {
    let is_installed = || -> Result<bool> {
        let images = images(tools, true, session)?;
        Ok(images.iter().any(|it| it.id == image))
    };
    let done = |installed| Installed {
        image: image.into(),
        installed,
    };
    if is_installed()? {
        return Ok(done(false));
    }
    let failed = |what: String| {
        Error::new(Code::AndroidSystemImageInstallFailed, what)
            .with("image", image)
            .with("license", !accept_licenses)
    };
    if !accept_licenses {
        let message = "Installing a system image accepts the licenses of the Android SDK.";
        return Err(failed(message.into()));
    }
    let output = fetch(tools, image, session, failed)?;
    if !is_installed()? {
        let message = format!("sdkmanager ended without installing {image}.");
        return Err(failed(message).with("output", tail(&output)));
    }
    Ok(done(true))
}

/// Accepts the SDK's licenses and has `sdkmanager` install `package`. `failed` makes the error.
pub(crate) fn fetch(
    tools: &Tools,
    package: &str,
    session: Session,
    failed: impl Fn(String) -> Error,
) -> Result<Output> {
    let failed = |what: String, output: &Output| failed(what).with("output", tail(output));
    let mut command = tools.sdkmanager()?;
    // Far more than there are licenses.
    let yes = "y\n".repeat(100);
    let limit = Session {
        deadline: session.deadline.min(Instant::now() + LICENSES),
        ..session
    };
    let output = run(command.arg("--licenses"), Some(&yes), limit)?;
    if let Some(complaint) = complaint(&output) {
        let message = format!("Could not accept the SDK licenses: {complaint}");
        return Err(failed(message, &output));
    }
    let output = run(tools.sdkmanager()?.arg(package), None, session)?;
    match complaint(&output) {
        None => Ok(output),
        Some(complaint) => {
            let message = format!("Could not install {package}: {complaint}");
            Err(failed(message, &output))
        }
    }
}

fn list(command: &mut Command, session: Session) -> Result<String> {
    let output = run(command, None, session)?;
    match complaint(&output) {
        None => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Some(complaint) => Err(query_failed(&complaint).with("output", tail(&output))),
    }
}

fn query_failed(problem: &str) -> Error {
    let message = format!("Could not read the Android SDK's catalog: {problem}");
    Error::new(Code::AndroidCatalogQueryFailed, message)
}

/// Runs an SDK program. What it says about success is in the output.
pub(crate) fn run(command: &mut Command, input: Option<&str>, session: Session) -> Result<Output> {
    let program = command.get_program().to_string_lossy().into_owned();
    let cannot_run = |error: io::Error| {
        let message = format!("Could not run {program}: {error}");
        let tool = Path::new(&program).file_name().unwrap_or_default();
        Error::new(Code::AndroidSdkToolMissing, message)
            .with("tool", tool.to_string_lossy())
            .with("program", program.clone())
    };
    let input = match input {
        None => Stdio::null(),
        Some(text) => {
            let _starting = process::spawn_lock();
            let (reader, mut writer) = io::pipe().map_err(cannot_run)?;
            // It is short enough for the pipe to hold.
            writer.write_all(text.as_bytes()).map_err(cannot_run)?;
            reader.into()
        }
    };
    let limits = Limits {
        deadline: session.deadline,
        stdout: OUTPUT_LIMIT,
        cancel: session.cancel,
    };
    let output = process::run_with_input(command, input, limits).map_err(cannot_run)?;
    match output.ending {
        Ending::Canceled => Err(Error::new(Code::Canceled, "Canceled.")),
        Ending::TimedOut => {
            let message = format!("{program} did not finish in time.");
            let tool = Path::new(&program).file_name().unwrap_or_default();
            Err(Error::new(Code::Timeout, message)
                .with("tool", tool.to_string_lossy())
                .with("program", program.clone()))
        }
        _ => Ok(output),
    }
}

pub(crate) fn text(output: &Output) -> String {
    let (stdout, stderr) = (&output.stdout, &output.stderr);
    format!(
        "{}\n{}",
        String::from_utf8_lossy(stdout),
        String::from_utf8_lossy(stderr)
    )
}

/// Progress is drawn over itself on one line.
fn lines(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    let lines = text.split(['\n', '\r']).map(str::trim);
    lines.filter(|line| !line.is_empty() && !line.contains("% "))
}

/// What went wrong in one line, or `None` if nothing did.
pub(crate) fn complaint(output: &Output) -> Option<String> {
    if output.succeeded() {
        return None;
    }
    let text = text(output);
    let error = text.split(['\n', '\r']).find_map(|line| {
        // It can come right after the progress, on the same line.
        let start = ["Error: ", "ERROR: "].iter().find_map(|it| line.find(it))?;
        Some(line[start + "Error: ".len()..].trim().to_owned())
    });
    let last = || {
        lines(&text)
            .rfind(|line| *line != "null")
            .map(str::to_owned)
    };
    Some(error.or_else(last).unwrap_or_else(|| match output.ending {
        Ending::Exited(code) => format!("it ended with status {code}"),
        Ending::Signaled(signal) => format!("signal {signal} ended it"),
        _ => "it wrote too much".into(),
    }))
}

/// The end of what a program said, for an error's details.
pub(crate) fn tail(output: &Output) -> String {
    let text = text(output);
    let lines: Vec<_> = lines(&text).collect();
    lines[lines.len().saturating_sub(20)..].join("\n")
}

fn parse_profiles(output: &str) -> Result<Vec<Profile>> {
    let mut profiles: Vec<Profile> = Vec::new();
    let mut is_list = false;
    for line in output.split(['\n', '\r']).map(str::trim) {
        is_list |= line.ends_with("Available devices definitions:");
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if key == "id" {
            // `id: 7 or "pixel_9"`. The number changes from one version to the next.
            let id = value
                .split_once(" or \"")
                .and_then(|(_, id)| id.strip_suffix('"'));
            profiles.push(Profile {
                id: id
                    .ok_or_else(|| query_failed(&format!("unknown profile {value}")))?
                    .into(),
                name: String::new(),
                manufacturer: None,
                tag: None,
            });
        } else if let Some(profile) = profiles.last_mut() {
            let text = || Some(value.to_owned()).filter(|value| !value.is_empty());
            match key.trim() {
                "Name" => profile.name = value.into(),
                "OEM" => profile.manufacturer = text(),
                "Tag" => profile.tag = text(),
                _ => {}
            }
        }
    }
    if !is_list {
        return Err(query_failed("avdmanager printed no list of devices"));
    }
    profiles.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(profiles)
}

/// Reads both forms: `sdkmanager` puts `|` between columns, and the Android CLI that newer
/// tools run in its place uses spaces, and slashes in IDs.
fn parse_images(output: &str) -> Result<Vec<Image>> {
    #[derive(Clone, Copy, PartialEq)]
    enum Section {
        Installed,
        Available,
        Other,
    }
    let mut section = None;
    let mut images: BTreeMap<String, Image> = BTreeMap::new();
    for line in output.split(['\n', '\r']).map(str::trim) {
        section = match line.to_lowercase().as_str() {
            "installed packages:" => Some(Section::Installed),
            "available packages:" => Some(Section::Available),
            // Its columns are others, and what is in it is in the other two as well.
            "available updates:" => Some(Section::Other),
            _ => section,
        };
        let Some(section) = section.filter(|section| *section != Section::Other) else {
            continue;
        };
        if !line.starts_with("system-images;") && !line.starts_with("system-images/") {
            continue;
        }
        let unknown = || query_failed(&format!("unknown system image {line}"));
        let (id, version, description) = if line.contains('|') {
            // Installed ones have their folder in a fourth column.
            let mut columns = line.split('|').map(str::trim);
            (columns.next(), columns.next(), columns.next())
        } else {
            // Between an installed one's version and description, there can be a newer one.
            let (id, rest) = line.split_once(' ').ok_or_else(unknown)?;
            let mut columns = rest.split("  ").map(str::trim).filter(|it| !it.is_empty());
            (Some(id), columns.next(), columns.last())
        };
        let (Some(id), Some(version), Some(description)) = (id, version, description) else {
            return Err(unknown());
        };
        let id = id.replace('/', ";");
        if !is_image_id(&id) || version.is_empty() {
            return Err(unknown());
        }
        let parts: Vec<_> = id.split(';').collect();
        let platform = parts[1].trim_start_matches("android-");
        let image = images.entry(id.clone()).or_insert_with(|| Image {
            // An extension level, as in `android-35-ext15`, is not part of the API level.
            api_level: platform.split("-ext").next().unwrap_or(platform).into(),
            tag: parts[2].into(),
            abi: parts[3].into(),
            description: String::new(),
            installed: false,
            installed_version: None,
            available_version: None,
            id: id.clone(),
        });
        image.description = description.into();
        if section == Section::Installed {
            image.installed = true;
            image.installed_version = Some(version.into());
        } else {
            image.available_version = Some(version.into());
        }
    }
    if section.is_none() {
        return Err(query_failed("sdkmanager printed no list of packages"));
    }
    Ok(images.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_java() {
        let folder = tempfile::tempdir().unwrap();
        let applications = folder.path().join("Applications");
        let home = folder.path().join("home");
        let mut host = Host {
            home: Some(home.clone()),
            ..Host::default()
        };
        assert_eq!(java_home(&host, &applications), None);
        let add = |applications: &Path| {
            let java = applications.join("Android Studio.app/Contents/jbr/Contents/Home");
            std::fs::create_dir_all(java.join("bin")).unwrap();
            assert_ne!(
                java_home(&host, &applications.join("none")).as_ref(),
                Some(&java)
            );
            std::fs::write(java.join("bin/java"), "").unwrap();
            java
        };
        let own = add(&home.join("Applications"));
        assert_eq!(java_home(&host, &applications), Some(own));
        let shared = add(&applications);
        assert_eq!(java_home(&host, &applications), Some(shared.clone()));
        host.vars.insert("JAVA_HOME".into(), " ".into());
        assert_eq!(java_home(&host, &applications), Some(shared));
        host.vars.insert("JAVA_HOME".into(), "/mine".into());
        assert_eq!(java_home(&host, &applications), Some("/mine".into()));

        let tools = Tools {
            avdmanager: Ok("a".into()),
            sdkmanager: Ok("s".into()),
            java_home: Some("/mine".into()),
            root: None,
        };
        for command in [tools.avdmanager().unwrap(), tools.sdkmanager().unwrap()] {
            let java = ("JAVA_HOME".as_ref(), Some("/mine".as_ref()));
            assert!(command.get_envs().any(|it| it == java));
        }
    }

    #[test]
    fn reads_both_forms_of_the_image_list() {
        let new = "Loading... [==   ] 25% Loading...\rInstalled packages:\n\
            \x20 emulator                                  37.2.13  ->  37.3.10  Android Emulator   \n\
            \x20 system-images/android-26/google_apis/arm64-v8a  3.0.0  ->  4.0.0  Google APIs   \n\
            \x20 system-images/android-35-ext15/default/x86_64   2.0.0             Plain  \n\
            Available packages:\n\
            \x20 system-images/android-26/google_apis/arm64-v8a  4.0.0             Google APIs   \n\
            \x20 system-images/android-37.2/android-tv/arm64-v8a 1                 TV\n";
        let old = "Installed packages:\n  Path | Version | Description | Location\n  ------- | ---\n\
            \x20 system-images;android-26;google_apis;arm64-v8a | 3.0.0 | Google APIs | system-images/x\n\
            \x20 system-images;android-35-ext15;default;x86_64 | 2.0.0 | Plain | system-images/y\n\n\
            Available Packages:\n  Path | Version | Description\n\
            \x20 system-images;android-26;google_apis;arm64-v8a | 4.0.0 | Google APIs\n\
            \x20 system-images;android-37.2;android-tv;arm64-v8a | 1 | TV\n\n\
            Available Updates:\n  ID | Installed | Available\n\
            \x20 system-images;android-26;google_apis;arm64-v8a | 3.0.0 | 4.0.0\n";
        let image = |api: &str, tag: &str, abi: &str, description: &str| Image {
            id: format!("system-images;android-{api};{tag};{abi}"),
            api_level: api.split('-').next().unwrap().into(),
            tag: tag.into(),
            abi: abi.into(),
            description: description.into(),
            installed: false,
            installed_version: None,
            available_version: None,
        };
        let expected = [
            Image {
                installed: true,
                installed_version: Some("3.0.0".into()),
                available_version: Some("4.0.0".into()),
                ..image("26", "google_apis", "arm64-v8a", "Google APIs")
            },
            Image {
                installed: true,
                installed_version: Some("2.0.0".into()),
                ..image("35-ext15", "default", "x86_64", "Plain")
            },
            Image {
                available_version: Some("1".into()),
                ..image("37.2", "android-tv", "arm64-v8a", "TV")
            },
        ];
        assert_eq!(parse_images(new).unwrap(), expected);
        assert_eq!(parse_images(old).unwrap(), expected);

        assert_eq!(parse_images("Installed packages:\n").unwrap(), []);
        for unknown in [
            "",
            "Something else",
            "Installed packages:\nsystem-images;android-26;google_apis | 1 | x",
            "Installed packages:\nsystem-images;android-26;a;b | 1",
        ] {
            let error = parse_images(unknown).unwrap_err();
            assert_eq!(error.code, Code::AndroidCatalogQueryFailed, "{unknown}");
        }
    }

    #[test]
    fn reads_the_profile_list() {
        let list = "Available devices definitions:\n\
            id: 0 or \"tv_4k\"\n    Name: Television (4K)\n    OEM : Google\n    Tag : android-tv\n\
            ---------\nid: 1 or \"Galaxy Nexus\"\n    Name: Galaxy: Nexus\n    OEM : \n---------\n";
        let profile =
            |id: &str, name: &str, manufacturer: Option<&str>, tag: Option<&str>| Profile {
                id: id.into(),
                name: name.into(),
                manufacturer: manufacturer.map(str::to_owned),
                tag: tag.map(str::to_owned),
            };
        let expected = [
            profile("Galaxy Nexus", "Galaxy: Nexus", None, None),
            profile(
                "tv_4k",
                "Television (4K)",
                Some("Google"),
                Some("android-tv"),
            ),
        ];
        assert_eq!(parse_profiles(list).unwrap(), expected);
        assert_eq!(
            parse_profiles("Available devices definitions:\n").unwrap(),
            []
        );
        for unknown in ["", "Available devices definitions:\nid: 7\n"] {
            let error = parse_profiles(unknown).unwrap_err();
            assert_eq!(error.code, Code::AndroidCatalogQueryFailed);
        }
    }

    #[test]
    fn finds_what_went_wrong() {
        let output = |ending, stdout: &str, stderr: &str| Output {
            ending,
            stdout: stdout.into(),
            stderr: stderr.into(),
            stderr_bytes: 0,
        };
        let failed = |stdout: &str, stderr: &str| {
            complaint(&output(Ending::Exited(1), stdout, stderr)).unwrap()
        };
        let progress = "Loading... [====   ] 25% Loading...       ";
        let device = "Error: No device found matching --device x.\nnull\n";
        assert_eq!(
            failed(&format!("{progress}{device}"), ""),
            "No device found matching --device x."
        );
        assert_eq!(
            failed(progress, "Java is too old\nnull\n"),
            "Java is too old"
        );
        assert_eq!(failed("", ""), "it ended with status 1");
        assert_eq!(complaint(&output(Ending::Exited(0), "", "Error: no")), None);
        assert_eq!(
            complaint(&output(Ending::Signaled(9), "", "")).unwrap(),
            "signal 9 ended it"
        );
    }

    #[test]
    fn knows_image_ids() {
        assert!(is_image_id(
            "system-images;android-37.2;google_apis;arm64-v8a"
        ));
        for id in [
            "",
            "platforms;android-37;a;b",
            "system-images;37;a;b",
            "system-images;android-37;a",
            "system-images;android-37;a;b;c",
            "system-images;android-37;--a;b",
            "system-images;android-37;a b;c",
        ] {
            assert!(!is_image_id(id), "{id}");
        }
    }
}
