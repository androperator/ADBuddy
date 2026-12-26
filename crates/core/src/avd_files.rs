//! Makes and deletes the files of AVDs.
//!
//! An AVD is a folder, and an `.ini` file in the AVD home that says where the folder is. New
//! ones are made where nobody looks and then moved into place, and old ones are moved out of
//! the way before they are erased. So others see all of an AVD or none of it, and the part
//! that has to be done while nobody uses the AVD takes no time.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, ErrorKind};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde::Serialize;

use crate::adb::Session;
use crate::avds::{self, Avd};
use crate::catalog::{self, Tools};
use crate::host::account_home;
use crate::{Code, Error, Result};

const NEW: &str = ".adbuddy-new-";
const TRASH: &str = ".adbuddy-trash-";
/// Nothing this old is still being made or erased.
const LEFTOVER: Duration = Duration::from_secs(24 * 60 * 60);
const BUILD: Duration = Duration::from_secs(120);

#[derive(Clone, Debug)]
pub struct NewAvd {
    pub name: String,
    /// A system image's ID, such as `system-images;android-36;google_apis;arm64-v8a`.
    pub image: String,
    /// A device profile's ID, such as `pixel_9`.
    pub profile: String,
    /// The size of internal storage.
    pub gigabytes: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Deleted {
    pub avd: String,
    pub deleted: bool,
}

/// A name that every Android tool takes, in one word and without a path in it.
pub fn is_valid_name(name: &str) -> bool {
    name.len() <= 80
        && name.starts_with(|first: char| first.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

/// A complete AVD that is not in its place yet. It is erased unless it gets there.
#[derive(Debug)]
pub struct Built {
    folder: PathBuf,
    name: String,
}

impl Drop for Built {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

impl Built {
    /// An empty folder for the files of `name`.
    #[doc(hidden)]
    pub fn begin(home: &Path, name: &str) -> io::Result<Self> {
        fs::create_dir_all(home)?;
        loop {
            let folder = home.join(unique(NEW));
            match fs::DirBuilder::new().mode(0o700).create(&folder) {
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                done => {
                    let name = name.into();
                    return done.map(|()| Self { folder, name });
                }
            }
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    fn ini(&self) -> PathBuf {
        self.folder.join(format!("{}.ini", self.name))
    }

    fn content(&self) -> PathBuf {
        self.folder.join(format!("{}.avd", self.name))
    }

    /// Has the files say where they will be, and how large the storage is.
    fn finish(&self, home: &Path, gigabytes: u32) -> io::Result<()> {
        let place = home.join(format!("{}.avd", self.name));
        let config = self.content().join("config.ini");
        let text = fs::read_to_string(&config)?;
        let text = text.replace(&*self.content().to_string_lossy(), &place.to_string_lossy());
        let size = format!("{gigabytes}G");
        fs::write(&config, with_value(&text, "disk.dataPartition.size", &size))?;

        let text = fs::read_to_string(self.ini())?;
        let mut text = with_value(&text, "path", &place.to_string_lossy());
        // It finds the AVD if the folder that has the AVD home is moved.
        if let Some(folder) = home.file_name() {
            let relative = Path::new(folder).join(format!("{}.avd", self.name));
            text = with_value(&text, "path.rel", &relative.to_string_lossy());
        }
        fs::write(self.ini(), text)
    }
}

fn with_value(text: &str, key: &str, value: &str) -> String {
    let is_key = |line: &str| line.split_once('=').is_some_and(|it| it.0.trim() == key);
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let line = format!("{key}={value}");
    match lines.iter_mut().find(|line| is_key(line)) {
        Some(found) => *found = line,
        None => lines.push(line),
    }
    lines.join("\n") + "\n"
}

/// Has the SDK make an AVD, but not in its place yet.
pub fn build(tools: &Tools, home: &Path, new: &NewAvd, session: Session) -> Result<Built> {
    let failed = |message: String| {
        Error::new(Code::AndroidAvdCreateFailed, message)
            .with("avd", new.name.clone())
            .with("image", new.image.clone())
            .with("profile", new.profile.clone())
    };
    let could_not = |error: io::Error| failed(format!("Could not write the AVD's files: {error}"));
    sweep(home);
    let built = Built::begin(home, &new.name).map_err(could_not)?;
    let mut command = tools.avdmanager()?;
    command
        .args(["create", "avd", "--name", &new.name])
        .args(["--package", &new.image, "--device", &new.profile])
        .env("ANDROID_AVD_HOME", &built.folder);
    let session = Session {
        deadline: session.deadline.min(Instant::now() + BUILD),
        ..session
    };
    let output = catalog::run(&mut command, None, session)?;
    if let Some(complaint) = catalog::complaint(&output) {
        // The SDK has no code for this.
        if catalog::text(&output).contains("Package path is not valid") {
            return Err(Error::new(
                Code::SystemImageNotInstalled,
                format!("The system image {} is not installed.", new.image),
            )
            .with("image", new.image.clone()));
        }
        return Err(failed(format!("avdmanager could not make it: {complaint}"))
            .with("output", catalog::tail(&output)));
    }
    if !built.ini().is_file() || !built.content().join("config.ini").is_file() {
        let message = "avdmanager made no AVD where it was told to.";
        return Err(failed(message.into()).with("output", catalog::tail(&output)));
    }
    built.finish(home, new.gigabytes).map_err(could_not)?;
    Ok(built)
}

/// The files of an AVD that was deleted or replaced, which are erased with this.
#[derive(Debug, Default)]
pub struct Trash {
    /// Where each was, and is now.
    moved: Vec<(PathBuf, PathBuf)>,
}

impl Drop for Trash {
    fn drop(&mut self) {
        for (_, path) in &self.moved {
            erase(path);
        }
    }
}

impl Trash {
    fn take(&mut self, path: &Path) -> io::Result<()> {
        let place = path.with_file_name(unique(TRASH));
        rename(path, &place)?;
        self.moved.push((path.into(), place));
        Ok(())
    }

    /// Tries it for each, and says what is still somewhere else. That is not erased either.
    fn put_back(mut self) -> Vec<String> {
        let mut left = Vec::new();
        for (path, place) in std::mem::take(&mut self.moved).into_iter().rev() {
            if let Err(error) = rename(&place, &path) {
                left.push(format!(
                    "{} is now {}: {error}",
                    path.display(),
                    place.display()
                ));
            }
        }
        left
    }
}

/// Deletes the files of `name`, and puts `built` there, if any. All of that happens or none
/// of it. If this process is killed meanwhile, there may be an `.ini` file without a folder,
/// which is no AVD and which this deletes too.
///
/// The caller makes sure that nothing uses the AVD.
pub fn swap(home: &Path, name: &str, built: Option<&Built>) -> Result<Trash> {
    let old = files_of(home, name, built.is_some())?;
    let failed = |error: io::Error| {
        let code = match built {
            Some(_) => Code::AndroidAvdCreateFailed,
            None => Code::EmulatorDeleteFailed,
        };
        let message = format!("Could not move the files of {name}: {error}");
        Error::new(code, message).with("avd", name)
    };
    let mut trash = Trash::default();
    let ini = home.join(format!("{name}.ini"));
    let mut is_written = false;
    let mut move_all = || {
        for path in &old {
            trash.take(path)?;
        }
        if let Some(built) = built {
            rename(&built.ini(), &ini)?;
            is_written = true;
            rename(&built.content(), &home.join(format!("{name}.avd")))?;
        }
        Ok(())
    };
    if let Err(error) = move_all() {
        // If there was an old one, that takes its place again whether this works or not.
        if is_written {
            let _ = fs::remove_file(&ini);
        }
        let left = trash.put_back();
        return Err(if left.is_empty() {
            failed(error)
        } else {
            failed(error).with("notPutBack", left)
        });
    }
    Ok(trash)
}

/// What to move away for deleting or replacing an AVD, in that order. The `.ini` file is
/// last: without it, nothing leads to the rest.
fn files_of(home: &Path, name: &str, is_replaced: bool) -> Result<Vec<PathBuf>> {
    let list = avds::list_in(home)?;
    let own = list.iter().find(|avd| avd.name == name);
    let shared = |path: &Path, why: String| {
        Error::new(Code::AvdFolderShared, why)
            .with("avd", name)
            .with("path", path.to_string_lossy())
    };
    let user = |path: &Path| {
        let mut others = list.iter().filter(|avd| avd.name != name);
        others.find(|avd| is_inside(&avd.path, path))
    };
    let unsafe_path = |path: &Path| {
        shared(
            path,
            format!(
                "Cannot safely remove {}. Only a regular AVD in its own standard folder can be removed.",
                path.display()
            ),
        )
    };
    if !is_valid_name(name) {
        return Err(unsafe_path(home));
    }
    let metadata = |path: &Path| match path.symlink_metadata() {
        Ok(meta) => Ok(Some(meta)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(unsafe_path(path)),
    };
    let standard = home.join(format!("{name}.avd"));
    let ini = home.join(format!("{name}.ini"));
    let registration = metadata(&ini)?;
    if let Some(meta) = &registration {
        if !meta.is_file() {
            return Err(unsafe_path(&ini));
        }
        let pointer = avds::read_ini(&ini).map_err(|_| unsafe_path(&ini))?;
        if pointer
            .get("path")
            .is_some_and(|path| !path.is_empty() && Path::new(path).is_relative())
        {
            return Err(unsafe_path(&ini));
        }
    }
    let mut files = Vec::new();
    // Canonical paths identify aliases, but never supply a path to rename or erase.
    if let Some(meta) = metadata(&standard)? {
        if !meta.is_dir() {
            return Err(unsafe_path(&standard));
        }
        let resolved = standard
            .canonicalize()
            .map_err(|_| unsafe_path(&standard))?;
        if account_home().is_some_and(|home| is_inside(&home, &resolved)) {
            return Err(unsafe_path(&standard));
        }
        if let Some(other) = user(&resolved) {
            if is_replaced || own.is_some_and(|avd| avd.path == resolved) {
                let message = format!("{} is the folder of {}.", standard.display(), other.name);
                return Err(shared(&standard, message).with("sharedWith", other.name.clone()));
            }
        } else {
            // A stale pointer does not give us ownership of a different folder
            // left at the default location. Empty remnants contain no data.
            let empty = fs::read_dir(&standard).is_ok_and(|mut entries| entries.next().is_none());
            if !empty && !own.is_some_and(|avd| avd.path == resolved && avd.problem.is_none()) {
                return Err(unsafe_path(&standard));
            }
            files.push(standard.clone());
        }
    }
    if let Some(Avd { path, .. }) = own
        && path.is_dir()
    {
        if let Some(other) = user(path) {
            let message = format!("{} has files of {} too.", path.display(), other.name);
            return Err(shared(path, message).with("sharedWith", other.name.clone()));
        }
        if standard.canonicalize().as_ref().ok() != Some(path) {
            return Err(unsafe_path(path));
        }
    }
    if registration.is_some() {
        files.push(ini);
    }
    Ok(files)
}

/// Whether `path` is `folder` or in it. Most Macs take small and capital letters for the same.
fn is_inside(path: &Path, folder: &Path) -> bool {
    lowercase(path).starts_with(lowercase(folder))
}

fn lowercase(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

/// Erases what runs that were killed have left.
fn sweep(home: &Path) {
    for entry in fs::read_dir(home).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if time_in(&name).is_some_and(|time| since_1970().saturating_sub(time) > LEFTOVER) {
            erase(&entry.path());
        }
    }
}

/// When [`unique`] made this name. A folder that was moved has older times itself.
fn time_in(name: &OsStr) -> Option<Duration> {
    let name = name.to_str()?;
    let rest = name.strip_prefix(NEW).or(name.strip_prefix(TRASH))?;
    let seconds = u64::from_str_radix(rest.split('-').next()?, 16).ok()?;
    Some(Duration::from_secs(seconds))
}

fn since_1970() -> Duration {
    let time = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    time.unwrap_or_default()
}

fn erase(path: &Path) {
    // Links are removed, not followed.
    let is_folder = path.symlink_metadata().is_ok_and(|data| data.is_dir());
    let _ = if is_folder {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
}

fn rename(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    tests::before_rename()?;
    fs::rename(from, to)
}

fn unique(prefix: &str) -> String {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let time = since_1970();
    let (seconds, nanos) = (time.as_secs(), time.subsec_nanos());
    format!(
        "{prefix}{seconds:x}-{nanos:x}-{}-{number}",
        std::process::id()
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::avds::Problem;

    type Hook = Box<dyn FnMut() -> io::Result<()>>;
    thread_local! {
        static HOOK: RefCell<Option<Hook>> = RefCell::default();
    }

    pub(super) fn before_rename() -> io::Result<()> {
        HOOK.with_borrow_mut(|hook| hook.as_mut().map_or(Ok(()), |hook| hook()))
    }

    fn write_avd(home: &Path, name: &str, folder: &Path, api: u32) {
        fs::create_dir_all(folder).unwrap();
        let config = format!("image.sysdir.1=system-images/android-{api}/default/arm64-v8a/\n");
        fs::write(folder.join("config.ini"), config).unwrap();
        fs::write(folder.join("userdata.img"), name).unwrap();
        let pointer = format!("path={}\n", folder.display());
        fs::write(home.join(format!("{name}.ini")), pointer).unwrap();
    }

    fn built(home: &Path, name: &str) -> Built {
        let built = Built::begin(home, name).unwrap();
        write_avd(&built.folder, name, &built.content(), 36);
        built.finish(home, 12).unwrap();
        built
    }

    /// Everything in the folder, with where links lead.
    fn listing(folder: &Path) -> Vec<String> {
        let mut found = Vec::new();
        let mut folders = vec![folder.to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() && !path.is_symlink() {
                    folders.push(path.clone());
                }
                found.push(path.to_string_lossy().into_owned());
            }
        }
        found.sort();
        found
    }

    fn api_of(home: &Path, name: &str) -> Option<String> {
        let avds = avds::list_in(home).unwrap();
        let avd = avds.into_iter().find(|avd| avd.name == name)?;
        match avd.problem {
            Some(problem) => {
                // What 0.4.x of the older tool takes for no AVD either.
                assert_eq!(problem, Problem::MissingFolder);
                None
            }
            None => avd.api_level,
        }
    }

    #[test]
    fn takes_only_names_that_are_one_word() {
        for name in ["Pixel_9", "a", "9.a-b", &"a".repeat(80)] {
            assert!(is_valid_name(name), "{name}");
        }
        for name in ["", ".", "..", "a b", "a/b", "-a", "é", &"a".repeat(81)] {
            assert!(!is_valid_name(name), "{name}");
        }
    }

    #[test]
    fn puts_a_new_avd_in_place() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().canonicalize().unwrap().join("avd");
        let new = built(&home, "New");
        let config = new.content().join("config.ini");
        let skin = format!("skin={}/skin\n", new.content().display());
        fs::write(
            &config,
            format!("a=1\ndisk.dataPartition.size = 10G\n{skin}"),
        )
        .unwrap();
        new.finish(&home, 12).unwrap();
        assert_eq!(avds::list_in(&home).unwrap(), []);
        drop(swap(&home, "New", Some(&new)).unwrap());
        drop(new);

        let place = home.join("New.avd");
        let config = fs::read_to_string(place.join("config.ini")).unwrap();
        let skin = format!("skin={}/skin", place.display());
        assert_eq!(
            config,
            format!("a=1\ndisk.dataPartition.size=12G\n{skin}\n")
        );
        let pointer = fs::read_to_string(home.join("New.ini")).unwrap();
        assert_eq!(
            pointer,
            format!("path={}\npath.rel=avd/New.avd\n", place.display())
        );
        assert_eq!(fs::read_dir(&home).unwrap().count(), 2);

        // One that is never put there leaves nothing.
        drop(built(&home, "Other"));
        assert_eq!(fs::read_dir(&home).unwrap().count(), 2);
    }

    /// Whatever moment this process is killed at, or a move fails at, others see the old
    /// AVD, the new one or none.
    #[test]
    fn replaces_and_deletes_all_or_nothing() {
        for is_replaced in [true, false] {
            for fails_at in 0.. {
                let folder = tempfile::tempdir().unwrap();
                let root = folder.path().canonicalize().unwrap();
                let home = root.join("avd");
                let content = home.join("P.avd");
                fs::create_dir_all(&home).unwrap();
                write_avd(&home, "P", &content, 35);
                let new = is_replaced.then(|| built(&home, "P"));
                let old_files = || {
                    let mut files = listing(&root);
                    files.retain(|path| !path.contains(NEW));
                    files
                };
                let before = old_files();

                let (mut step, seen) = (0, home.clone());
                HOOK.set(Some(Box::new(move || {
                    let api = api_of(&seen, "P");
                    assert!(matches!(api.as_deref(), None | Some("35" | "36")));
                    step += 1;
                    if step == fails_at + 1 {
                        return Err(io::Error::other("test"));
                    }
                    Ok(())
                })));
                let result = swap(&home, "P", new.as_ref());
                HOOK.set(None);
                let is_done = result.is_ok();
                if let Err(error) = &result {
                    assert_eq!(error.details.get("notPutBack"), None);
                    assert_eq!(old_files(), before);
                }
                drop((result, new));
                let api = api_of(&home, "P");
                if !is_done {
                    assert_eq!(api.as_deref(), Some("35"));
                    assert_eq!(fs::read(content.join("userdata.img")).unwrap(), b"P");
                    continue;
                }
                assert!(fails_at >= 2);
                assert_eq!(api.as_deref(), is_replaced.then_some("36"));
                let left = listing(&root);
                let is_left = |part: &str| left.iter().any(|path| path.contains(part));
                assert!(!is_left(".adbuddy"), "{left:?}");
                assert_eq!(is_left("P."), is_replaced);
                break;
            }
        }
    }

    /// Any moves can fail, those that undo others too, and the new `.ini` file can be gone.
    /// Every old file is then in its place or where the error says.
    #[test]
    fn never_loses_an_old_avd() {
        for is_replaced in [true, false] {
            for fails in 1_u32..64 {
                for loses_ini in [false, true] {
                    let folder = tempfile::tempdir().unwrap();
                    let home = folder.path().canonicalize().unwrap();
                    write_avd(&home, "P", &home.join("P.avd"), 35);
                    let old_ini = fs::read(home.join("P.ini")).unwrap();
                    let new = is_replaced.then(|| built(&home, "P"));
                    let (mut step, ini) = (0, home.join("P.ini"));
                    HOOK.set(Some(Box::new(move || {
                        let is_failing = fails >> step & 1 == 1;
                        step += 1;
                        // The new one has its place from the third move on.
                        if loses_ini && step == 4 {
                            let _ = fs::remove_file(&ini);
                        }
                        if is_failing {
                            return Err(io::Error::other("test"));
                        }
                        Ok(())
                    })));
                    let result = swap(&home, "P", new.as_ref());
                    HOOK.set(None);
                    let Err(error) = result else {
                        continue;
                    };
                    let said = error.details.get("notPutBack");
                    let said: Vec<String> = said
                        .map(|said| serde_json::from_value(said.clone()).unwrap())
                        .unwrap_or_default();
                    let mut places = BTreeMap::new();
                    for line in &said {
                        let (path, rest) = line.split_once(" is now ").unwrap();
                        places.insert(path.to_owned(), rest.split(": ").next().unwrap());
                    }
                    let now = |name: &str| {
                        let path = home.join(name);
                        let place = places.get(&*path.to_string_lossy());
                        place.map_or(path, PathBuf::from)
                    };
                    let at = format!("{is_replaced} {fails:b} {loses_ini}: {said:?}");
                    assert_eq!(fs::read(now("P.ini")).ok(), Some(old_ini), "{at}");
                    let data = fs::read(now("P.avd").join("userdata.img"));
                    assert_eq!(data.ok().as_deref(), Some(&b"P"[..]), "{at}");
                }
            }
        }
    }

    #[test]
    fn deletes_what_is_left_of_an_avd() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().canonicalize().unwrap();
        // Neither a folder nor anything to say where one is.
        fs::write(home.join("A.ini"), "").unwrap();
        // The folder is not one of an AVD, so it stays.
        let documents = home.join("documents");
        fs::create_dir(&documents).unwrap();
        fs::write(home.join("B.ini"), format!("path={}", documents.display())).unwrap();
        // One that never got its settings.
        fs::create_dir(home.join("C.avd")).unwrap();
        fs::write(home.join("C.ini"), "").unwrap();
        assert_eq!(
            swap(&home, "B", None).unwrap_err().code,
            Code::AvdFolderShared
        );
        fs::remove_file(home.join("B.ini")).unwrap();
        for name in ["A", "C"] {
            drop(swap(&home, name, None).unwrap());
        }
        assert_eq!(listing(&home), [documents.to_string_lossy()]);
    }

    #[test]
    fn refuses_unrelated_content_before_moving_any_files() {
        for pointer in ["custom", "link", "relative", "stale"] {
            for replace in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let home = root.path().join("avd");
                fs::create_dir(&home).unwrap();
                let external = root.path().join("documents");
                fs::create_dir(&external).unwrap();
                let standard = home.join("P.avd");
                let target = match pointer {
                    "link" => {
                        symlink(&external, &standard).unwrap();
                        standard
                    }
                    "stale" => {
                        fs::create_dir(&standard).unwrap();
                        fs::write(standard.join("sentinel"), "keep").unwrap();
                        root.path().join("missing")
                    }
                    "relative" => {
                        fs::create_dir(&standard).unwrap();
                        fs::write(standard.join("config.ini"), "color=blue").unwrap();
                        PathBuf::from("P.avd")
                    }
                    _ => {
                        fs::write(external.join("config.ini"), "color=blue").unwrap();
                        external.clone()
                    }
                };
                fs::write(external.join("sentinel"), "keep").unwrap();
                fs::write(home.join("P.ini"), format!("path={}", target.display())).unwrap();
                let new = replace.then(|| built(&home, "P"));
                let before = listing(root.path());
                let error = swap(&home, "P", new.as_ref()).unwrap_err();
                assert_eq!(error.code, Code::AvdFolderShared);
                assert_eq!(listing(root.path()), before);
                assert_eq!(fs::read(external.join("sentinel")).unwrap(), b"keep");
            }
        }
    }

    #[test]
    fn leaves_what_belongs_to_others() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let home = root.join("avd");
        fs::create_dir(&home).unwrap();
        write_avd(&home, "P", &home.join("P.avd"), 35);
        let point = |name: &str, folder: &Path| {
            let text = format!("path={}", folder.display());
            fs::write(home.join(format!("{name}.ini")), text).unwrap();
        };
        let refuse = |name: &str, built: Option<&Built>, others: Option<&str>| {
            let before = listing(&root);
            let error = swap(&home, name, built).unwrap_err();
            assert_eq!(error.code, Code::AvdFolderShared, "{name}");
            let shared = error.details.get("sharedWith");
            assert_eq!(shared.and_then(|name| name.as_str()), others, "{name}");
            assert_eq!(listing(&root), before);
        };

        // Two names of one folder.
        point("Alias", &home.join("P.avd"));
        refuse("P", None, Some("Alias"));
        refuse("Alias", None, Some("P"));
        refuse("P", Some(&built(&home, "P")), Some("Alias"));
        fs::remove_file(home.join("Alias.ini")).unwrap();

        // Folders that have more in them.
        fs::write(home.join("config.ini"), "a=1").unwrap();
        point("Home", &home);
        refuse("Home", None, Some("P"));
        fs::remove_file(home.join("P.ini")).unwrap();
        fs::remove_file(home.join("config.ini")).unwrap();
        fs::write(root.join("config.ini"), "a=1").unwrap();
        point("Home", &root);
        refuse("Home", None, None);
        fs::remove_file(home.join("Home.ini")).unwrap();

        // Another AVD has the folder that one of this name would have.
        point("Q", &home.join("P.avd"));
        refuse("P", Some(&built(&home, "P")), Some("Q"));
        fs::write(home.join("P.ini"), format!("path={}/none", home.display())).unwrap();
        drop(swap(&home, "P", None).unwrap());
        assert!(home.join("P.avd/userdata.img").is_file());
        assert!(!home.join("P.ini").exists());
    }

    #[test]
    fn erases_only_old_leftovers() {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path();
        let old = (since_1970() - LEFTOVER - Duration::from_secs(60)).as_secs();
        for (name, stays) in [
            (format!("{NEW}{old:x}-0-1-0"), false),
            (format!("{TRASH}{old:x}-0-1-0"), false),
            (unique(NEW), true),
            (unique(TRASH), true),
            (format!("{TRASH}x"), true),
            (".adbuddy".into(), true),
            ("P.avd".into(), true),
        ] {
            let path = home.join(name);
            fs::create_dir_all(path.join("a")).unwrap();
            sweep(home);
            assert_eq!(path.exists(), stays, "{}", path.display());
        }
        // An old AVD that was moved away a moment ago is not an old leftover.
        let path = home.join(unique(TRASH));
        fs::create_dir(&path).unwrap();
        let time = SystemTime::now() - 10 * LEFTOVER;
        fs::File::open(&path).unwrap().set_modified(time).unwrap();
        sweep(home);
        assert!(path.exists());
    }
}
