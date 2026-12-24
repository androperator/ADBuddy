//! Where the clips of a recording go: first a hidden folder, then their final names.

use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::media::private_folder;
use crate::recording::{Warning, WarningCode};
use crate::screenshot_files::{base_name, make_folder};
use crate::{Code, Error, Result};

/// What the name of a hidden folder starts with.
pub(crate) const HIDDEN: &str = ".adbuddy-recording";

/// Inside the destination, so that a clip only has to be renamed. It goes when it is empty:
/// a clip that could not be moved stays, and the folder with it.
pub(crate) struct Hidden {
    destination: PathBuf,
    path: PathBuf,
}

impl Hidden {
    pub(crate) fn new(destination: &Path) -> Result<Self> {
        let destination = make_folder(destination)?;
        match private_folder(&destination, HIDDEN) {
            Ok(path) => Ok(Self { destination, path }),
            Err(error) => {
                let message = format!("Could not save in {}: {error}", destination.display());
                Err(Error::new(Code::OutputFailed, message)
                    .with("output", destination.to_string_lossy()))
            }
        }
    }

    /// The recorder adds a number and `.mp4` for each clip.
    pub(crate) fn base(&self) -> PathBuf {
        self.path.join("clip")
    }

    /// The finished clips in order, and whether the recorder left one that is not finished.
    /// `may_be_whole` is for a clip that only lacks its name.
    pub(crate) fn clips(&self, may_be_whole: bool) -> (Vec<PathBuf>, bool) {
        let mut clips = Vec::new();
        loop {
            let clip = self.path.join(format!("clip.{:04}.mp4", clips.len() + 1));
            if clip.is_file() {
                clips.push(clip);
                continue;
            }
            let unfinished = clip.with_extension("mp4.inprogress");
            if !unfinished.is_file() {
                return (clips, false);
            }
            if may_be_whole {
                clips.push(unfinished);
                return (clips, false);
            }
            // Without its end, nothing can play it.
            let _ = fs::remove_file(unfinished);
            return (clips, true);
        }
    }

    /// Gives the clips names that belong together. One that cannot be moved keeps its place.
    pub(crate) fn publish(
        &self,
        clips: Vec<PathBuf>,
        device: &str,
        time: SystemTime,
        with_frames: bool,
        warnings: &mut Vec<Warning>,
    ) -> Vec<PathBuf> {
        let mut stay = |clip: PathBuf, error: &std::io::Error| {
            warnings.push(Warning {
                code: WarningCode::ClipNotMoved,
                message: format!("A clip could not get its name, and stays here: {error}"),
                file: Some(clip.clone()),
            });
            clip
        };
        let names = match self.claim(clips.len(), device, time, with_frames) {
            Ok(names) => names,
            Err(error) => return clips.into_iter().map(|clip| stay(clip, &error)).collect(),
        };
        let move_one = |(clip, name): (PathBuf, PathBuf)| match fs::rename(&clip, &name) {
            Ok(()) => name,
            Err(error) => {
                // This is our empty claim.
                let _ = fs::remove_file(&name);
                stay(clip, &error)
            }
        };
        clips.into_iter().zip(names).map(move_one).collect()
    }

    /// Takes every name first, with empty files, so that nothing can be replaced. With frames,
    /// the names of the framed copies have to be free too.
    fn claim(
        &self,
        count: usize,
        device: &str,
        time: SystemTime,
        with_frames: bool,
    ) -> std::io::Result<Vec<PathBuf>> {
        let mut number = 1;
        loop {
            let base = base_name(device, time, number);
            let name = |at: usize| match count {
                1 => format!("{base}.mp4"),
                _ => format!("{base}_{at:02}.mp4"),
            };
            let names: Vec<_> = (1..=count)
                .map(|at| self.destination.join(name(at)))
                .collect();
            let failed = names.iter().enumerate().find_map(|(at, name)| {
                if with_frames && framed_name(name).exists() {
                    return Some((at, ErrorKind::AlreadyExists.into()));
                }
                let error = File::create_new(name).err()?;
                Some((at, error))
            });
            let Some((at, error)) = failed else {
                return Ok(names);
            };
            for ours in &names[..at] {
                let _ = fs::remove_file(ours);
            }
            if error.kind() != ErrorKind::AlreadyExists {
                return Err(error);
            }
            number += 1;
        }
    }
}

/// The name of a clip's framed copy.
pub(crate) fn framed_name(clip: &Path) -> PathBuf {
    let stem = clip.file_stem().unwrap_or_default().to_string_lossy();
    clip.with_file_name(format!("{stem}_framed.mp4"))
}

/// Moves a file to a name on the same disk, unless that is taken.
pub(crate) fn move_new(from: &Path, to: &Path) -> std::io::Result<()> {
    File::create_new(to)?;
    fs::rename(from, to).inspect_err(|_| {
        // This is our empty claim.
        let _ = fs::remove_file(to);
    })
}

impl Drop for Hidden {
    fn drop(&mut self) {
        // This refuses if anything is still in it.
        let _ = fs::remove_dir(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    const TIME: SystemTime = UNIX_EPOCH;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("adbuddy-recording-files-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }

        fn names(&self) -> Vec<String> {
            let entries = fs::read_dir(&self.0).unwrap();
            let mut names: Vec<_> = entries
                .map(|it| it.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn recorded(folder: &Folder, count: usize) -> Hidden {
        let hidden = Hidden::new(&folder.0).unwrap();
        for at in 1..=count {
            fs::write(hidden.path.join(format!("clip.{at:04}.mp4")), [at as u8]).unwrap();
        }
        hidden
    }

    #[test]
    fn clips_of_one_recording_share_a_number() {
        let folder = Folder::new("share");
        let base = base_name("A b", TIME, 1);
        for taken in [format!("{base}_01.mp4"), format!("{base}_03.mp4")] {
            fs::create_dir_all(&folder.0).unwrap();
            fs::write(folder.0.join(&taken), "other").unwrap();
            let hidden = recorded(&folder, 3);
            let mut warnings = Vec::new();
            let (clips, is_cut) = hidden.clips(false);
            let clips = hidden.publish(clips, "A b", TIME, false, &mut warnings);
            let expected = [1, 2, 3].map(|at| folder.0.join(format!("{base}-2_{at:02}.mp4")));
            assert_eq!((&clips[..], is_cut), (&expected[..], false));
            assert_eq!(fs::read(&clips[2]).unwrap(), [3]);
            assert_eq!(fs::read(folder.0.join(&taken)).unwrap(), b"other");
            assert!(warnings.is_empty());
            drop(hidden);
            assert_eq!(folder.names().len(), 4, "{:?}", folder.names());
            fs::remove_dir_all(&folder.0).unwrap();
        }
    }

    #[test]
    fn the_names_of_framed_copies_have_to_be_free_too() {
        let folder = Folder::new("framed");
        fs::create_dir_all(&folder.0).unwrap();
        let base = base_name("A", TIME, 1);
        fs::write(folder.0.join(format!("{base}_02_framed.mp4")), "other").unwrap();
        for (with_frames, start) in [(true, format!("{base}-2")), (false, base)] {
            let hidden = recorded(&folder, 2);
            let clips = hidden.clips(false).0;
            let clips = hidden.publish(clips, "A", TIME, with_frames, &mut Vec::new());
            let expected = [1, 2].map(|at| folder.0.join(format!("{start}_{at:02}.mp4")));
            assert_eq!(clips, expected);
        }
        // Two recordings, and nothing left of a name that was given up.
        assert_eq!(folder.names().len(), 5);
    }

    #[test]
    fn recordings_that_end_at_the_same_moment_do_not_mix() {
        let folder = Folder::new("together");
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let hidden = recorded(&folder, 2);
                    let clips =
                        hidden.publish(hidden.clips(false).0, "A", TIME, false, &mut Vec::new());
                    assert_eq!(clips.len(), 2);
                    for (at, clip) in clips.iter().enumerate() {
                        assert_eq!(fs::read(clip).unwrap(), [at as u8 + 1]);
                    }
                });
            }
        });
        assert_eq!(folder.names().len(), 16);
    }

    #[test]
    fn a_clip_that_cannot_be_moved_stays() {
        let folder = Folder::new("stays");
        let hidden = recorded(&folder, 2);
        let clips = hidden.clips(false).0;
        fs::set_permissions(&folder.0, fs::Permissions::from_mode(0o500)).unwrap();
        let mut warnings = Vec::new();
        let left = hidden.publish(clips.clone(), "A", TIME, false, &mut warnings);
        fs::set_permissions(&folder.0, fs::Permissions::from_mode(0o700)).unwrap();
        // The superuser may write anywhere.
        // SAFETY: this takes nothing and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        assert_eq!(left, clips);
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[1].file.as_ref(), Some(&clips[1]));
        drop(hidden);
        assert_eq!(fs::read(&clips[1]).unwrap(), [2]);
    }

    #[test]
    fn an_unfinished_clip_goes_unless_it_is_whole() {
        for (may_be_whole, expected) in [(false, (1, true)), (true, (2, false))] {
            let folder = Folder::new("unfinished");
            let hidden = recorded(&folder, 1);
            fs::write(hidden.path.join("clip.0002.mp4.inprogress"), "").unwrap();
            let (clips, is_cut) = hidden.clips(may_be_whole);
            assert_eq!((clips.len(), is_cut), expected);
            let time = TIME + Duration::from_secs(1);
            let clips = hidden.publish(clips, "A", time, false, &mut Vec::new());
            assert!(clips.iter().all(|clip| clip.extension().unwrap() == "mp4"));
            drop(hidden);
            assert_eq!(folder.names().len(), expected.0);
        }
    }
}
