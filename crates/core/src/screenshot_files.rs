//! Saves the images of one screenshot under matching names.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::screenshot::Target;
use crate::{Code, Error, Result};

/// An image, and what follows the common part of its name.
pub struct Part<'a> {
    pub suffix: &'a str,
    pub png: &'a [u8],
}

/// Saves all parts or, if one of the names is taken, tries the next name for all of them. The
/// folder is made if it is not there. Returns the paths in the order of `parts`.
pub fn save(folder: &Path, device: &str, time: SystemTime, parts: &[Part]) -> Result<Vec<PathBuf>> {
    let folder = make_folder(folder)?;
    let mut number = 1;
    loop {
        let base = base_name(device, time, number);
        let paths: Vec<_> = parts
            .iter()
            .map(|part| folder.join(format!("{base}{}.png", part.suffix)))
            .collect();
        match save_all(&paths, parts) {
            Ok(()) => return Ok(paths),
            Err(error) if error.code == Code::OutputExists => number += 1,
            Err(error) => return Err(error),
        }
    }
}

/// Makes the folder if it is not there, and returns its whole path.
pub(crate) fn make_folder(folder: &Path) -> Result<PathBuf> {
    let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_owned());
    fs::create_dir_all(&folder).map_err(|error| {
        Error::new(
            Code::OutputFailed,
            format!("Could not make the folder {}: {error}", folder.display()),
        )
        .with("output", folder.to_string_lossy())
    })?;
    Ok(folder)
}

/// What the names of all files start with that belong together. `number` is above 1 if the
/// names before it are taken.
pub(crate) fn base_name(device: &str, time: SystemTime, number: u32) -> String {
    let base = format!("{}_{}", name_part(device), timestamp(time));
    match number {
        1 => base,
        _ => format!("{base}-{number}"),
    }
}

/// After a name turns out to be taken, none of ours is left.
fn save_all(paths: &[PathBuf], parts: &[Part]) -> Result<()> {
    let targets: Vec<_> = paths
        .iter()
        .map(|path| Target::new(path, false))
        .collect::<Result<_>>()?;
    for (at, (target, part)) in targets.iter().zip(parts).enumerate() {
        let Err(error) = target.save(part.png) else {
            continue;
        };
        let saved = &paths[..at];
        if error.code == Code::OutputExists {
            for path in saved {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }
        let saved: Vec<_> = saved.iter().map(|path| path.to_string_lossy()).collect();
        return Err(error.with("saved", saved));
    }
    Ok(())
}

fn name_part(device: &str) -> String {
    let words: Vec<_> = device
        .split(|letter: char| !letter.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        "Android-Device".into()
    } else {
        words.join("-")
    }
}

/// In this computer's time zone, such as `2026-12-25_093005_042`.
fn timestamp(time: SystemTime) -> String {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs() as _;
    // SAFETY: an all-zero `tm` is valid, and both pointers are to local values.
    let local = unsafe {
        let mut local: libc::tm = std::mem::zeroed();
        libc::localtime_r(&seconds, &mut local);
        local
    };
    format!(
        "{:04}-{:02}-{:02}_{:02}{:02}{:02}_{:03}",
        local.tm_year + 1900,
        local.tm_mon + 1,
        local.tm_mday,
        local.tm_hour,
        local.tm_min,
        local.tm_sec,
        since.subsec_millis()
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn names_have_only_letters_numbers_and_hyphens() {
        for (device, expected) in [
            ("Pixel 9 Pro", "Pixel-9-Pro"),
            ("  a/b\\c: d  ", "a-b-c-d"),
            ("../..", "Android-Device"),
            ("", "Android-Device"),
            ("Téléphone 携帯", "Téléphone-携帯"),
        ] {
            assert_eq!(name_part(device), expected, "{device}");
        }
    }

    const TIME: Duration = Duration::from_millis(1_000_000_042);

    fn folder(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("adbuddy-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        path
    }

    fn names(folder: &Path) -> Vec<String> {
        let entries = fs::read_dir(folder).unwrap();
        let mut names: Vec<_> = entries
            .map(|it| it.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn three(content: &[u8]) -> [Part<'_>; 3] {
        ["", "_framed", "_framed_50"].map(|suffix| Part {
            suffix,
            png: content,
        })
    }

    #[test]
    fn all_images_get_the_next_number_if_one_name_is_taken() {
        let time = UNIX_EPOCH + TIME;
        for taken in 0..3 {
            let folder = folder(&format!("taken{taken}"));
            let first = save(&folder, "A b", time, &three(b"1")).unwrap();
            for (at, path) in first.iter().enumerate() {
                if at != taken {
                    fs::remove_file(path).unwrap();
                }
            }
            let second = save(&folder, "A b", time, &three(b"2")).unwrap();
            let start = format!("A-b_{}-2", timestamp(time));
            let expected =
                ["", "_framed", "_framed_50"].map(|end| folder.join(format!("{start}{end}.png")));
            assert_eq!(second, expected);
            assert_eq!(fs::read(&first[taken]).unwrap(), b"1");
            assert_eq!(names(&folder).len(), 4);
            fs::remove_dir_all(folder).unwrap();
        }
    }

    #[test]
    fn those_that_save_at_the_same_moment_do_not_mix() {
        let folder = folder("together");
        std::thread::scope(|scope| {
            for writer in 0..8u8 {
                let folder = &folder;
                scope.spawn(move || {
                    for _ in 0..10 {
                        let content = [writer];
                        let paths = save(folder, "A", UNIX_EPOCH + TIME, &three(&content)).unwrap();
                        for path in paths {
                            assert_eq!(fs::read(path).unwrap(), content);
                        }
                    }
                });
            }
        });
        // Nothing of an attempt that had to give up is left.
        assert_eq!(names(&folder).len(), 8 * 10 * 3);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_name_that_is_taken_late_leaves_none_of_ours() {
        let folder = folder("late");
        fs::create_dir(&folder).unwrap();
        // The first one takes the name of the second.
        let paths = [folder.join("a.png"), folder.join("a.png")];
        let parts = [b"1", b"2"].map(|png| Part { suffix: "", png });
        let error = save_all(&paths, &parts).unwrap_err();
        assert_eq!(error.code, Code::OutputExists);
        assert!(names(&folder).is_empty());
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn says_what_was_saved_before_a_failure() {
        let folder = folder("half");
        let long = "x".repeat(300);
        let parts = [("", b"1"), (&*long, b"2")].map(|(suffix, png)| Part { suffix, png });
        let error = save(&folder, "A", UNIX_EPOCH + TIME, &parts).unwrap_err();
        assert_eq!(error.code, Code::OutputFailed);
        let saved = folder.join(&names(&folder)[0]);
        assert_eq!(error.details["saved"], serde_json::json!([saved]));
        fs::remove_dir_all(folder).unwrap();
    }
}
