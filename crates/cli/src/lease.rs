//! Runs `adbuddy lease`, on the computers that offer it.

use adbuddy_core::Result;
use adbuddy_core::adb::Adb;
use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use serde_json::{Value, json};

use crate::args::{Lease, LeaseUse};

/// What `capabilities` says about leases.
pub fn capability() -> Value {
    let reason = (!is_supported()).then_some("unsupportedPlatform");
    json!({ "available": reason.is_none(), "reason": reason })
}

pub fn run(command: &Lease) -> Result<Value> {
    #[cfg(target_os = "macos")]
    if is_supported() {
        return mac::run(command);
    }
    let _ = command;
    Err(unsupported())
}

pub fn unsupported() -> adbuddy_core::Error {
    adbuddy_core::Error::new(
        adbuddy_core::Code::LeaseUnsupportedPlatform,
        "Leases work only on Macs with Apple silicon.",
    )
}

#[cfg(target_os = "macos")]
pub use mac::{marks, store, with_engine};

/// Makes sure that the caller may change this device: with a lease of theirs, or because
/// nobody has it. Where there are no leases, everyone may.
pub fn allow_change(
    wanted: &LeaseUse,
    serial: &str,
    adb: &Adb,
    host: &Host,
    cancel: &Cancel,
) -> Result<()> {
    if wanted.ignore_lease {
        return Ok(());
    }
    if !is_supported() {
        return match &wanted.lease {
            Some(_) => Err(unsupported()),
            None => Ok(()),
        };
    }
    #[cfg(target_os = "macos")]
    return mac::allow_change(wanted.lease.as_deref(), serial, adb, host, cancel);
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (serial, adb, host, cancel);
        Ok(())
    }
}

/// The caller's lease, if the environment names one. The second name is what the older tool
/// calls it.
#[cfg(target_os = "macos")]
pub fn inherited(host: &Host) -> Result<Option<String>> {
    let [ours, older] = ["ADBUDDY_LEASE", "EMULATOR_LEASE"]
        .map(|name| host.var(name).map(|it| it.to_string_lossy().into_owned()));
    if let (Some(ours), Some(older)) = (&ours, &older)
        && ours != older
    {
        return Err(adbuddy_core::Error::new(
            adbuddy_core::Code::Usage,
            "ADBUDDY_LEASE and EMULATOR_LEASE name different leases.",
        )
        .with("setOnly", "ADBUDDY_LEASE"));
    }
    Ok(ours.or(older))
}

pub fn is_supported() -> bool {
    #[cfg(target_os = "macos")]
    return adbuddy_lease::host::is_apple_silicon();
    #[cfg(not(target_os = "macos"))]
    false
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::{Duration, Instant};

    use adbuddy_core::adb::Adb;
    use adbuddy_core::avds::Avd;
    use adbuddy_core::host::Host;
    use adbuddy_core::process::{self, Cancel, Limits};
    use adbuddy_core::{Code, Error, Result, sdk};
    use adbuddy_lease::acquire::{Request, Wanted};
    use adbuddy_lease::boot::Start;
    use adbuddy_lease::engine::Engine;
    use adbuddy_lease::marks::Mark;
    use adbuddy_lease::records::Owner;
    use adbuddy_lease::store::{LOCK_WAIT, Store};
    use adbuddy_lease::{Mac, phones};
    use adbuddy_lease::{avds, endpoint};
    use serde_json::{Value, json};

    use crate::args::{AcquireArgs, Form, Lease, SdkOptions, StartOptions, Switch};
    use crate::{cancel_on_signal, choice};

    const TEST_ROOT: &str = "ADBUDDY_TEST_LEASE_ROOT";

    /// Runs `work` with everything that concerns this Mac's leases.
    pub fn with_engine<T>(
        options: &SdkOptions,
        work: impl FnOnce(&Engine) -> Result<T>,
    ) -> Result<T> {
        let host = Host::from_process();
        let store = store(&host)?;
        let choice = choice(options);
        // Not every command needs them, and one that does says what is missing.
        let adb = Adb::locate(&choice, &host);
        let world = Mac::new(adb, sdk::emulator(&choice, &host), &host)?;
        let cancel = cancel_on_signal()?;
        work(&Engine {
            world: &world,
            store,
            cancel: Some(cancel),
        })
    }

    pub(super) fn allow_change(
        lease: Option<&str>,
        serial: &str,
        adb: &Adb,
        host: &Host,
        cancel: &Cancel,
    ) -> Result<()> {
        let lease = match lease {
            Some(lease) => Some(lease.to_owned()),
            None => super::inherited(host)?,
        };
        let store = store(host)?;
        // Then it does not matter which adb server has the device.
        if lease.is_none() && store.read()?.is_empty() && store.read_phones()?.is_empty() {
            return Ok(());
        }
        let no_emulator = Error::new(Code::AndroidSdkToolMissing, "This starts no emulator.");
        let world = Mac::new(Ok(adb.clone()), Err(no_emulator), host)?;
        let engine = Engine {
            world: &world,
            store,
            cancel: Some(cancel),
        };
        match lease {
            Some(lease) => engine.permit(&lease, Some(serial)).map(drop)?,
            None => engine.refuse_if_taken(serial)?,
        }
        Ok(())
    }

    pub fn marks(host: &Host, avds: &[Avd]) -> Result<Vec<Option<Mark>>> {
        let store = store(host)?;
        let not_needed = || Error::new(Code::AndroidSdkToolMissing, "This only reads records.");
        let world = Mac::new(Err(not_needed()), Err(not_needed()), host)?;
        let engine = Engine {
            world: &world,
            store,
            cancel: None,
        };
        Ok(engine.marks(avds)?)
    }

    pub fn store(host: &Host) -> Result<Store> {
        Ok(Store::new(root(host, cfg!(debug_assertions))?))
    }

    pub fn run(command: &Lease) -> Result<Value> {
        with_engine(options(command), |engine| run_with(engine, command))
    }

    fn run_with(engine: &Engine, command: &Lease) -> Result<Value> {
        let host = Host::from_process();
        // A phone or an emulator, whichever the lease is for.
        let is_phone = |lease: &str| Ok::<_, Error>(engine.phone_of(lease)?.is_some());
        Ok(match command {
            Lease::Acquire(args) => match &args.phone {
                Some(phone) => json!(engine.acquire_phone(&phones::Request {
                    phone: phone.clone(),
                    purpose: args.purpose.clone(),
                    owner: owner(args, &host, engine.cancel)?,
                    time: args.ttl,
                    wait: args.wait.unwrap_or_default(),
                    reclaim: args.reclaim,
                })?),
                None => json!(engine.acquire(&Request {
                    wanted: wanted(args),
                    port: args.port,
                    purpose: args.purpose.clone(),
                    owner: owner(args, &host, engine.cancel)?,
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
            Lease::Holder { device, .. } => json!(engine.holder(device)?),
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
            | Lease::Holder { sdk, .. }
            | Lease::Hold { sdk, .. }
            | Lease::Unhold { sdk, .. }
            | Lease::Maintenance { sdk, .. } => sdk,
        }
    }

    /// The folder with the leases. A debug build never uses the real one, so that no test can,
    /// whatever it forgets.
    fn root(host: &Host, is_debug_build: bool) -> Result<PathBuf> {
        let not_ready = |message: &str| Err(Error::new(Code::LeasesNotReady, message));
        let Some(named) = host.vars.get(TEST_ROOT).map(PathBuf::from) else {
            if is_debug_build {
                return not_ready("A debug build of adbuddy does not use this Mac's leases.");
            }
            return Store::default_root().ok_or_else(|| {
                Error::new(Code::LeaseStoreError, "This account has no home folder.")
            });
        };
        // Whatever names a path has, only a folder made for tests has this in it.
        if !named.is_absolute() || !named.join("made-for-tests").is_file() {
            return not_ready("ADBUDDY_TEST_LEASE_ROOT does not name a folder made for tests.");
        }
        // There, nothing says which of this Mac's devices and AVDs someone has leased.
        if endpoint::resolve(host)? == 5037 {
            return not_ready(
                "Leases for tests need an adb server of their own, named by \
                 ANDROID_ADB_SERVER_PORT.",
            );
        }
        if avds::home(host) == avds::home(&Host::default()) {
            return not_ready(
                "Leases for tests need an AVD folder of their own, named by ANDROID_AVD_HOME.",
            );
        }
        Ok(named)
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

    fn owner(args: &AcquireArgs, host: &Host, cancel: Option<&Cancel>) -> Result<Owner> {
        const LABELS: [&str; 3] = [
            "ANDROPERATOR_LEASE_OWNER",
            "CLAUDE_SESSION_ID",
            "CODEX_THREAD_ID",
        ];
        let label = LABELS.iter().find_map(|name| host.var(name));
        let label = label.map(|label| label.to_string_lossy().into_owned());
        // Others check later whether this folder is still there, from wherever they are.
        let worktree = match (&args.worktree, &args.owner_host) {
            (Some(folder), Some(_)) if folder.is_absolute() => Some(folder.clone()),
            (Some(folder), None) => {
                // One that is not there would end the lease at once.
                Some(folder.canonicalize().map_err(|error| {
                    Error::new(Code::Usage, format!("--worktree cannot be used: {error}"))
                })?)
            }
            (Some(_), _) => {
                let message = "--worktree must be a full path if the owner is on another computer.";
                return Err(Error::new(Code::Usage, message));
            }
            (None, Some(_)) => None,
            (None, None) => cancel
                .and_then(git_worktree)
                .or_else(|| std::env::current_dir().ok()),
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

    #[cfg(test)]
    mod tests {
        use std::path::Path;

        use super::*;

        fn host(vars: &[(&str, &Path)]) -> Host {
            let vars = vars.iter().map(|(name, value)| {
                let value = value.as_os_str().to_owned();
                ((*name).to_owned(), value)
            });
            Host {
                vars: vars.collect(),
                ..Host::default()
            }
        }

        #[test]
        fn only_a_release_build_uses_the_real_leases() {
            let real = Store::default_root().unwrap();
            assert_eq!(root(&host(&[]), false).unwrap(), real);
            let refused = |host: &Host, is_debug_build| {
                let error = root(host, is_debug_build).unwrap_err();
                assert_eq!(error.code, Code::LeasesNotReady, "{host:?}");
            };
            refused(&host(&[]), true);

            let folder = tempfile::tempdir().unwrap();
            let (made, link) = (folder.path().join("made"), folder.path().join("link"));
            std::fs::create_dir(&made).unwrap();
            std::fs::write(made.join("made-for-tests"), "").unwrap();
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let port = ("ANDROID_ADB_SERVER_PORT", Path::new("1"));
            let avds = ("ANDROID_AVD_HOME", folder.path());
            for is_debug_build in [true, false] {
                let missing = folder.path().join("missing");
                for named in [Path::new(""), Path::new("made"), &missing, &real, &link] {
                    refused(&host(&[(TEST_ROOT, named), port, avds]), is_debug_build);
                }
                let own = (TEST_ROOT, made.as_path());
                assert_eq!(
                    root(&host(&[own, port, avds]), is_debug_build).unwrap(),
                    made
                );

                // Its leases say nothing about this Mac's own devices and AVDs.
                refused(&host(&[own, avds]), is_debug_build);
                let usual = ("ANDROID_ADB_SERVER_PORT", Path::new("5037"));
                refused(&host(&[own, usual, avds]), is_debug_build);
                refused(&host(&[own, port]), is_debug_build);
                let usual = adbuddy_lease::avds::home(&Host::default()).unwrap();
                let usual = ("ANDROID_AVD_HOME", usual.as_path());
                refused(&host(&[own, port, usual]), is_debug_build);
            }
        }
    }
}
