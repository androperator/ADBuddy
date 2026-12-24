//! Runs `adbuddy lease`, on the computers and in the builds that offer it.

use adbuddy_core::Result;
use serde_json::{Value, json};

use crate::args::Lease;

/// What `capabilities` says about leases.
pub fn capability() -> Value {
    let reason = if !is_supported() {
        Some("unsupportedPlatform")
    } else if !cfg!(feature = "test-leases") {
        Some("notBuilt")
    } else {
        None
    };
    json!({ "available": reason.is_none(), "reason": reason })
}

pub fn run(command: &Lease) -> Result<Value> {
    #[cfg(target_os = "macos")]
    if is_supported() {
        return mac::run(command);
    }
    let _ = command;
    Err(adbuddy_core::Error::new(
        adbuddy_core::Code::LeaseUnsupportedPlatform,
        "Leases work only on Macs with Apple silicon.",
    ))
}

fn is_supported() -> bool {
    #[cfg(target_os = "macos")]
    return adbuddy_lease::host::is_apple_silicon();
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg(target_os = "macos")]
mod mac {
    use std::os::unix::fs::MetadataExt;
    use std::path::{Component, Path, PathBuf};
    use std::process::Command;
    use std::time::{Duration, Instant};

    use adbuddy_core::adb::Adb;
    use adbuddy_core::host::Host;
    use adbuddy_core::process::{self, Cancel, Limits};
    use adbuddy_core::{Code, Error, Result, sdk};
    use adbuddy_lease::acquire::{Request, Wanted};
    use adbuddy_lease::avds;
    use adbuddy_lease::boot::Start;
    use adbuddy_lease::engine::Engine;
    use adbuddy_lease::records::Owner;
    use adbuddy_lease::store::{LOCK_WAIT, Store};
    use adbuddy_lease::{Mac, phones};
    use serde_json::{Value, json};

    use crate::args::{AcquireArgs, Form, Lease, SdkOptions, StartOptions, Switch};
    use crate::{cancel_on_signal, choice};

    pub fn run(command: &Lease) -> Result<Value> {
        let host = Host::from_process();
        let store = store(&host)?;
        let choice = choice(options(command));
        // Not every command needs them, and one that does says what is missing.
        let adb = Adb::locate(&choice, &host);
        let world = Mac::new(adb, sdk::emulator(&choice, &host), &host)?;
        let cancel = cancel_on_signal()?;
        let engine = Engine {
            world: &world,
            store,
            cancel: Some(cancel),
        };
        // A phone or an emulator, whichever the lease is for.
        let is_phone = |lease: &str| Ok::<_, Error>(engine.phone_of(lease)?.is_some());
        Ok(match command {
            Lease::Acquire(args) => match &args.phone {
                Some(phone) => json!(engine.acquire_phone(&phones::Request {
                    phone: phone.clone(),
                    purpose: args.purpose.clone(),
                    owner: owner(args, &host, cancel)?,
                    time: args.ttl,
                    wait: args.wait.unwrap_or_default(),
                    reclaim: args.reclaim,
                })?),
                None => json!(engine.acquire(&Request {
                    wanted: wanted(args),
                    port: args.port,
                    purpose: args.purpose.clone(),
                    owner: owner(args, &host, cancel)?,
                    time: args.ttl,
                    wait: args.wait.unwrap_or_default(),
                    start: start(&args.start),
                })?),
            },
            Lease::Check {
                id, device, avd, ..
            } => {
                let device = device.as_deref();
                // A phone is no AVD, which the other one says.
                if avd.is_empty() && is_phone(&id.lease)? {
                    json!(engine.check_phone(&id.lease, device)?)
                } else {
                    let avds: Vec<&str> = avd.iter().map(String::as_str).collect();
                    json!(engine.check(&id.lease, device, &avds)?)
                }
            }
            Lease::Renew { id, ttl, .. } if is_phone(&id.lease)? => {
                json!(engine.renew_phone(&id.lease, *ttl)?)
            }
            Lease::Renew { id, ttl, .. } => json!(engine.renew(&id.lease, *ttl)?),
            Lease::Restart { id, start: it, .. } => json!(engine.restart(&id.lease, &start(it))?),
            Lease::Release { id, stop, .. } if !stop && is_phone(&id.lease)? => {
                json!(engine.release_phone(&id.lease)?)
            }
            Lease::Release { id, stop, .. } => json!(engine.release(&id.lease, *stop)?),
            Lease::Recover { avd, .. } => {
                json!({ "avd": avd, "records": engine.recover(avd)? })
            }
            Lease::Status { adb } => json!(engine.status(adb.timeout.unwrap_or(LOCK_WAIT))?),
            Lease::Hold { phone, note, .. } => {
                json!(engine.hold_phone(&phone.phone, note.as_deref())?)
            }
            Lease::Unhold { phone, .. } => json!(engine.unhold_phone(&phone.phone)?),
            Lease::Maintenance { state, .. } => {
                let on = *state == Switch::On;
                engine.set_maintenance(on)?;
                json!({ "maintenance": on })
            }
        })
    }

    fn options(command: &Lease) -> &SdkOptions {
        match command {
            Lease::Acquire(args) => &args.sdk,
            Lease::Status { adb } => &adb.sdk,
            Lease::Check { sdk, .. }
            | Lease::Renew { sdk, .. }
            | Lease::Restart { sdk, .. }
            | Lease::Release { sdk, .. }
            | Lease::Recover { sdk, .. }
            | Lease::Hold { sdk, .. }
            | Lease::Unhold { sdk, .. }
            | Lease::Maintenance { sdk, .. } => sdk,
        }
    }

    /// Until this is proven to work beside the older tool, it never uses the real leases.
    fn store(host: &Host) -> Result<Store> {
        let not_ready = |message: &str| Error::new(Code::LeasesNotReady, message);
        if !cfg!(feature = "test-leases") {
            return Err(not_ready("This adbuddy does not offer leases yet."));
        }
        let root = host.var("ADBUDDY_TEST_LEASE_ROOT").map(PathBuf::from);
        let root = root
            .filter(|root| root.is_absolute())
            .ok_or_else(|| not_ready("ADBUDDY_TEST_LEASE_ROOT does not name a folder."))?;
        let real = Store::default_root()
            .ok_or_else(|| not_ready("This account has no home folder, so nothing is safe."))?;
        // `..` could lead out of a folder that is only made later, and the disk has its own
        // rules for which other letters are the same.
        let place = Place::of(&root);
        let is_plain = !root.components().any(|it| it == Component::ParentDir)
            && place.rest.iter().all(|name| name.is_ascii());
        if !is_plain || overlap(&place, &Place::of(&real)) {
            return Err(not_ready(
                "ADBUDDY_TEST_LEASE_ROOT leads to the real leases, or has .. or special letters \
                 in it.",
            ));
        }
        Ok(Store::new(root))
    }

    /// Where a path leads, whatever names its folders have.
    struct Place {
        /// Device and inode of each folder that exists, the innermost first.
        folders: Vec<(u64, u64)>,
        /// The names below those, in small letters, because the disk ignores case.
        rest: Vec<String>,
    }

    impl Place {
        fn of(path: &Path) -> Self {
            let mut rest = Vec::new();
            for folder in path.ancestors() {
                if let Ok(found) = folder.canonicalize() {
                    let folders = found.ancestors().filter_map(|it| it.metadata().ok());
                    rest.reverse();
                    return Self {
                        folders: folders.map(|it| (it.dev(), it.ino())).collect(),
                        rest,
                    };
                }
                let name = folder.file_name().unwrap_or_default();
                rest.push(name.to_string_lossy().to_lowercase());
            }
            Self {
                folders: Vec::new(),
                rest,
            }
        }

        fn is_in(&self, other: &Self) -> bool {
            let Some(folder) = other.folders.first() else {
                return true;
            };
            if other.rest.is_empty() {
                return self.folders.contains(folder);
            }
            self.folders.first() == Some(folder) && self.rest.starts_with(&other.rest)
        }
    }

    fn overlap(one: &Place, other: &Place) -> bool {
        one.is_in(other) || other.is_in(one)
    }

    fn wanted(args: &AcquireArgs) -> Wanted {
        match &args.avd {
            Some(name) => Wanted::Avd {
                name: name.clone(),
                take_running: args.take_running,
                reclaim: args.reclaim,
            },
            None => Wanted::Any {
                api: args.api,
                form: args.form.map(|form| match form {
                    Form::Phone => avds::Form::Phone,
                    Form::Fold => avds::Form::Fold,
                    Form::Tablet => avds::Form::Tablet,
                    Form::Wear => avds::Form::Wear,
                    Form::Tv => avds::Form::Tv,
                    Form::Auto => avds::Form::Auto,
                }),
                play_store: args.playstore.then_some(true),
            },
        }
    }

    fn start(options: &StartOptions) -> Start {
        let usual = Start::default();
        Start {
            window: options.window,
            audio: options.audio,
            boot_limit: options.boot_timeout.unwrap_or(usual.boot_limit),
            ..usual
        }
    }

    fn owner(args: &AcquireArgs, host: &Host, cancel: &Cancel) -> Result<Owner> {
        const LABELS: [&str; 3] = [
            "ANDROPERATOR_LEASE_OWNER",
            "CLAUDE_SESSION_ID",
            "CODEX_THREAD_ID",
        ];
        let label = LABELS.iter().find_map(|name| host.var(name));
        let label = label.map(|label| label.to_string_lossy().into_owned());
        // Others check later whether this folder is still there, from wherever they are.
        let worktree = match (&args.worktree, &args.owner_host) {
            (Some(folder), _) if folder.is_absolute() => Some(folder.clone()),
            (Some(folder), None) if !folder.as_os_str().is_empty() => {
                let folder = folder
                    .canonicalize()
                    .or_else(|_| std::path::absolute(folder));
                Some(folder.map_err(|error| {
                    Error::new(Code::Usage, format!("--worktree cannot be used: {error}"))
                })?)
            }
            (Some(_), _) => {
                let message = "--worktree must be a full path if the owner is on another computer.";
                return Err(Error::new(Code::Usage, message));
            }
            (None, Some(_)) => None,
            (None, None) => git_worktree(cancel).or_else(|| std::env::current_dir().ok()),
        };
        Ok(Owner {
            label: args.owner.clone().or(label),
            worktree: worktree.map(|folder| folder.to_string_lossy().into_owned()),
            host: args.owner_host.clone(),
        })
    }

    fn git_worktree(cancel: &Cancel) -> Option<PathBuf> {
        let limits = Limits {
            deadline: Instant::now() + Duration::from_secs(5),
            stdout: 64 * 1024,
            cancel,
        };
        let mut git = Command::new("git");
        let output = process::run(git.args(["rev-parse", "--show-toplevel"]), limits).ok()?;
        let folder = String::from_utf8(output.stdout.clone()).ok()?;
        let folder = PathBuf::from(folder.trim_end_matches('\n'));
        (output.succeeded() && folder.is_absolute()).then_some(folder)
    }
}
