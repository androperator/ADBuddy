//! Uses leases from a process of its own, so that the tests can stop or kill it at a
//! chosen moment. It is not part of any release.

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(target_os = "macos")]
mod mac {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::{Ipv4Addr, TcpListener};
    use std::path::PathBuf;
    use std::time::Duration;

    use adbuddy_core::adb::{Adb, AdbSource};
    use adbuddy_core::emulator::Mode;
    use adbuddy_core::host::Host;
    use adbuddy_lease::acquire::{self, Wanted};
    use adbuddy_lease::boot::Start;
    use adbuddy_lease::engine::Engine;
    use adbuddy_lease::launch::{Journal, Outcome, Program};
    use adbuddy_lease::ordinary;
    use adbuddy_lease::phones;
    use adbuddy_lease::records::{LaunchProcess, Owner};
    use adbuddy_lease::store::{LOCK_WAIT, Store};
    use adbuddy_lease::{Error, Mac, Result};
    use serde::Serialize;
    use serde_json::{Value, json};

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            ["hold", root] => {
                let store = Store::new(root);
                let _section = store.lock(LOCK_WAIT, None).unwrap();
                println!("locked");
                wait_for_stdin_to_close();
            }
            ["count", root, file, times] => count(root, file, times.parse().unwrap()),
            ["launch", root, log, stop, program, rest @ ..] => launch(
                root,
                stop,
                &Program {
                    path: PathBuf::from(program),
                    args: rest.iter().map(|arg| arg.into()).collect(),
                    env: vec![("DRIVER_TEST".into(), "from the launch".into())],
                    log: PathBuf::from(log),
                },
            ),
            ["inspect", file] => inspect(file),
            ["operate", root, emulator, name, request] => operate(root, emulator, name, request),
            // As an emulator is started, because tools look for these words.
            ["-avd", name, "-port", port, ..] => emulator(name, port.parse().unwrap()),
            _ => panic!("unknown command: {args:?}"),
        }
    }

    /// Has only what the lease code needs of an emulator: a console that gives the AVD's
    /// name and ends the process. A file beside the AVDs tells the tests' adb server of it.
    fn emulator(name: &str, port: u16) {
        // A test that is killed cannot end this, and there are few ports.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(300));
            std::process::exit(1);
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        if let Some(avds) = std::env::var_os("ANDROID_AVD_HOME") {
            let adb = std::env::var("ANDROID_ADB_SERVER_PORT").unwrap();
            let file = PathBuf::from(avds).with_file_name("running");
            let partial = file.with_extension("partial");
            std::fs::write(&partial, format!("{port} {} {adb}", std::process::id())).unwrap();
            std::fs::rename(partial, file).unwrap();
        }
        println!("ready");
        let is_stubborn = std::env::var_os("DRIVER_STUBBORN").is_some();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            stream.write_all(b"Android Console\r\nOK\r\n").unwrap();
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                let reply = match line.as_deref() {
                    Ok("kill") if !is_stubborn => std::process::exit(0),
                    Ok("avd name") => format!("{name}\r\nOK\r\n"),
                    Ok(_) => "OK\r\n".into(),
                    Err(_) => break,
                };
                if stream.write_all(reply.as_bytes()).is_err() {
                    break;
                }
            }
        }
    }

    /// Does one operation, as `operate` in `tests/old-engines/engine.mjs` does.
    fn operate(root: &str, emulator: &str, name: &str, request: &str) {
        let request: Value = serde_json::from_str(request).unwrap();
        let adb = Adb {
            path: "/none".into(),
            source: AdbSource::AdbOption,
        };
        let world = Mac::new(Ok(adb), Ok(emulator.into()), &Host::from_process())
            .unwrap()
            .with_console_token(PathBuf::from(root).with_file_name("console-token"));
        let engine = Engine {
            world: &world,
            store: Store::new(root),
            cancel: None,
        };
        println!("{}", result_of(&engine, name, &request));
    }

    fn result_of(engine: &Engine, name: &str, request: &Value) -> Value {
        fn json(result: Result<impl Serialize>) -> Value {
            match result {
                Ok(done) => json!({ "ok": done }),
                Err(error) => json!({ "code": error.code(), "message": error.to_string() }),
            }
        }
        let text = |name: &str| request[name].as_str().unwrap_or_default();
        let lease = text("lease");
        let time = Duration::from_secs(request["ttlSeconds"].as_u64().unwrap_or(600));
        match name {
            "acquire" => json(engine.acquire(&acquire::Request {
                wanted: Wanted::Avd {
                    name: text("avd").into(),
                    take_running: false,
                    reclaim: false,
                },
                port: request["port"].as_u64().map(|port| port as u16),
                purpose: text("purpose").into(),
                owner: Owner::default(),
                time,
                wait: Duration::ZERO,
                start: Start::default(),
            })),
            "check" => json(engine.check(lease, None, &[])),
            "renew" => json(engine.renew(lease, time)),
            "maintenance" => json(engine.set_maintenance(request == "on")),
            "release" => json(engine.release(lease, request["stop"] == true)),
            "restart" => json(engine.restart(lease, &Start::default())),
            "recover" => json(engine.recover(text("avd"))),
            "status" => json(engine.status(LOCK_WAIT)),
            "startOrdinary" => json(engine.start_emulator(&ordinary::Request {
                avd: text("name").into(),
                mode: Mode::Cold,
                headless: true,
                reuse: false,
                lease: None,
                developer_options: false,
                boot_limit: Duration::from_secs(180),
            })),
            "acquirePhone" => json(engine.acquire_phone(&phones::Request {
                phone: text("phone").into(),
                purpose: text("purpose").into(),
                owner: Owner::default(),
                time,
                wait: Duration::ZERO,
                reclaim: false,
            })),
            "checkPhone" => json(engine.check_phone(lease, None)),
            "holdPhone" => json(engine.hold_phone(text("phone"), None)),
            "unholdPhone" => json(engine.unhold_phone(text("phone"))),
            _ => panic!("unknown operation: {name}"),
        }
    }

    fn wait_for_stdin_to_close() {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    }

    /// Adds one to the number in a file, holding the lock each time.
    fn count(root: &str, file: &str, times: usize) {
        for _ in 0..times {
            let store = Store::new(root);
            let _section = store.lock(LOCK_WAIT, None).unwrap();
            let seen: usize = std::fs::read_to_string(file).unwrap().parse().unwrap();
            std::thread::sleep(Duration::from_millis(1));
            std::fs::write(file, (seen + 1).to_string()).unwrap();
        }
    }

    /// Reports each step, and stops for good at the one named `stop`.
    struct Steps<'a> {
        stop: &'a str,
    }

    impl Steps<'_> {
        fn at(&self, step: &str) {
            println!("{step}");
            if self.stop == step {
                wait_for_stdin_to_close();
            }
        }
    }

    impl Journal for Steps<'_> {
        fn identified(&mut self, process: LaunchProcess) -> Result<()> {
            let identity = process.identity;
            println!(
                "{}",
                json!({
                    "pid": identity.pid,
                    "pgid": process.pgid,
                    "startSec": identity.start_sec,
                    "startUsec": identity.start_usec,
                })
            );
            self.at("identified");
            if self.stop == "refuse" {
                return Err(Error::LaunchFailed("refused by the test".into()));
            }
            Ok(())
        }

        fn granted(&mut self) -> Result<()> {
            self.at("granted");
            Ok(())
        }
    }

    fn launch(root: &str, stop: &str, program: &Program) {
        // What a program must not inherit.
        // SAFETY: nothing in this process depends on these signals, and `blocked` is set
        // before it is read.
        unsafe {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
            libc::signal(libc::SIGUSR1, libc::SIG_IGN);
            let mut blocked = std::mem::zeroed();
            libc::sigemptyset(&mut blocked);
            libc::sigaddset(&mut blocked, libc::SIGTERM);
            libc::pthread_sigmask(libc::SIG_BLOCK, &blocked, std::ptr::null_mut());
            libc::dup2(2, 77);
        }
        let store = Store::new(root);
        let section = store.lock(LOCK_WAIT, None).unwrap();
        let outcome = section.launch(program, &mut Steps { stop });
        drop(section);
        match outcome {
            Ok(Outcome::PossiblyLaunched) => {
                println!("launched");
                wait_for_stdin_to_close();
            }
            Ok(Outcome::ExecFailed(error)) => println!("exec failed {:?}", error.raw_os_error()),
            Err(error) => println!("failed: {error}"),
        }
    }

    /// Writes down what this program was given, then runs until it is killed.
    fn inspect(file: &str) {
        // SAFETY: each call only reads this process's own state into locals.
        let seen = unsafe {
            let fds: Vec<i32> = (0..1024)
                .filter(|fd| libc::fcntl(*fd, libc::F_GETFD) != -1)
                .collect();
            let mut mask = std::mem::zeroed();
            libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut mask);
            let blocked: Vec<i32> = (1..32)
                .filter(|signal| libc::sigismember(&mask, *signal) == 1)
                .collect();
            // Rust itself ignores SIGPIPE at startup.
            let changed: Vec<i32> = (1..32)
                .filter(|signal| *signal != libc::SIGPIPE)
                .filter(|signal| {
                    let mut action: libc::sigaction = std::mem::zeroed();
                    libc::sigaction(*signal, std::ptr::null(), &mut action);
                    action.sa_sigaction == libc::SIG_IGN
                })
                .collect();
            json!({
                "pid": libc::getpid(),
                "pgid": libc::getpgrp(),
                "sid": libc::getsid(0),
                "fds": fds,
                "blocked": blocked,
                "ignored": changed,
                "env": std::env::var("DRIVER_TEST").ok(),
            })
        };
        println!("to the log");
        let partial = format!("{file}.partial");
        std::fs::write(&partial, seen.to_string()).unwrap();
        std::fs::rename(partial, file).unwrap();
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }
}
