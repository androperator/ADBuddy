//! Stands in for adb, Android and an SDK with an emulator, for tests with real processes.

use std::fs::File;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use adbuddy_core::adb::{Adb, AdbSource};
use adbuddy_core::host::Host;
use adbuddy_core::process::Cancel;
use adbuddy_lease::acquire::{Acquired, Request, Wanted};
use adbuddy_lease::boot::Start;
use adbuddy_lease::engine::Engine;
use adbuddy_lease::records::Owner;
use adbuddy_lease::store::Store;
use adbuddy_lease::{Error, Mac};

use super::*;

pub fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut length = [0; 4];
    stream.read_exact(&mut length).ok()?;
    let length = usize::from_str_radix(std::str::from_utf8(&length).ok()?, 16).ok()?;
    let mut text = vec![0; length];
    stream.read_exact(&mut text).ok()?;
    String::from_utf8(text).ok()
}

/// The part of adb and Android that leases need, for the one emulator that `running` names.
pub struct Android {
    pub running: PathBuf,
    pub is_booted: AtomicBool,
    /// Which process it was written for: a new emulator starts without one.
    pub marker: Mutex<(u64, String)>,
    /// Hardware serials of phones that are connected.
    pub phones: Mutex<Vec<String>>,
    /// The next command with this in it gets no answer, and this hears of it.
    pub silence: Mutex<Option<(&'static str, Sender<()>)>>,
}

impl Android {
    /// Starts an adb server that only this test talks to.
    pub fn serve(root: &Path) -> (Arc<Self>, u16) {
        let android = Arc::new(Self {
            running: root.join("running"),
            is_booted: true.into(),
            marker: Mutex::default(),
            phones: Mutex::default(),
            silence: Mutex::default(),
        });
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = android.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                // One that gets no answer must not keep the others waiting.
                let server = server.clone();
                std::thread::spawn(move || server.answer(stream.unwrap()));
            }
        });
        (android, port)
    }

    /// The console port, the process and the adb server's port that it was started with.
    pub fn emulator(&self) -> Option<(u64, u64, u64)> {
        let text = std::fs::read_to_string(&self.running).ok()?;
        let numbers: Vec<u64> = text.split(' ').map(|part| part.parse().unwrap()).collect();
        is_running(numbers[1]).then(|| (numbers[0], numbers[1], numbers[2]))
    }

    pub fn boot_id(pid: u64) -> String {
        format!("0b2f7a52-8a1c-4e9e-9a53-{pid:012x}")
    }

    pub fn answer(&self, mut stream: TcpStream) {
        let Some(request) = read_request(&mut stream) else {
            return;
        };
        let emulator = self.emulator();
        if request == "host:devices" {
            let mut list = emulator.map_or(String::new(), |(port, ..)| {
                format!("emulator-{port}\tdevice\n")
            });
            for phone in &*self.phones.lock().unwrap() {
                list += &format!("{phone}\tdevice\n");
            }
            let _ = write!(stream, "OKAY{:04x}{list}", list.len());
            return;
        }
        let phones = self.phones.lock().unwrap().clone();
        // The older tools do not ask for the connection's number.
        let is_numbered = request.starts_with("host:tport:serial:");
        let okay: &[u8] = if is_numbered {
            b"OKAY\x07\0\0\0\0\0\0\0"
        } else {
            b"OKAY"
        };
        let request = request.replace("host:tport:serial:", "host:transport:");
        let phone = request.strip_prefix("host:transport:");
        if let Some(phone) = phone.filter(|phone| phones.iter().any(|it| it == phone)) {
            stream.write_all(okay).unwrap();
            let command = read_request(&mut stream).unwrap();
            assert!(command.contains("getprop ro.serialno; "));
            return reply(&mut stream, &format!("{phone}\nModel\n0\n0\nboot\n"));
        }
        let Some((port, pid, _)) = emulator else {
            let _ = stream.write_all(b"FAIL0004gone");
            return;
        };
        assert_eq!(request, format!("host:transport:emulator-{port}"));
        stream.write_all(okay).unwrap();
        let command = read_request(&mut stream).unwrap();
        let silence = {
            let mut silence = self.silence.lock().unwrap();
            silence.take_if(|(part, _)| command.contains(*part))
        };
        if let Some((_, heard)) = silence {
            heard.send(()).unwrap();
            // Until whoever asked gives up or dies.
            let _ = stream.read_to_end(&mut Vec::new());
            return;
        }
        let mut marker = self.marker.lock().unwrap();
        if marker.0 != pid {
            *marker = (pid, String::new());
        }
        let output = if command.contains("; echo ==; ") {
            format!("{}\n==\n{}", marker.1, Self::boot_id(pid))
        } else if command.ends_with("boot_id") {
            Self::boot_id(pid)
        } else if command.ends_with("getprop sys.boot_completed") {
            let is_booted = self.is_booted.load(Ordering::SeqCst);
            if is_booted { "1" } else { "" }.into()
        } else {
            if command.contains("rm -f") {
                assert!(command.contains(&marker.1));
                marker.1.clear();
            } else if let Some((_, rest)) = command.split_once("echo ") {
                marker.1 = rest.split(' ').next().unwrap().into();
            }
            marker.1.clone()
        };
        reply(&mut stream, &(output + "\n"));
    }
}

/// What a shell command printed, and that it succeeded.
fn reply(stream: &mut TcpStream, output: &str) {
    let length = (output.len() as u32).to_le_bytes();
    let reply = [
        b"OKAY\x01",
        &length[..],
        output.as_bytes(),
        b"\x03\x01\0\0\0\0",
    ];
    // Whoever asked may be gone.
    let _ = stream.write_all(&reply.concat());
}

/// A console port that no other test has while the file is open, also none that runs in
/// another copy of this repository.
pub fn take_port() -> (File, u16) {
    // Other runs may be using them all.
    let give_up = Instant::now() + Duration::from_secs(900);
    while Instant::now() < give_up {
        for port in [5578, 5580, 5582, 5584] {
            let file = turn(&format!("port-{port}"));
            // A real emulator may have it.
            if file.try_lock().is_ok() && TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
                return (file, port);
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("emulators use every port this test could take");
}

/// A file to lock, so that what only one test on this Mac may do is done by one.
pub fn turn(name: &str) -> File {
    File::create(std::env::temp_dir().join(format!("adbuddy-test-{name}"))).unwrap()
}

pub fn mac(adb: &Path, emulator: &Path, adb_port: u16, avd_home: &Path) -> Mac {
    let vars = [
        ("ANDROID_AVD_HOME", avd_home.as_os_str().to_owned()),
        ("ANDROID_ADB_SERVER_PORT", adb_port.to_string().into()),
    ];
    let host = Host {
        vars: vars.map(|(name, value)| (name.to_owned(), value)).into(),
        ..Host::default()
    };
    let adb = Adb {
        path: adb.into(),
        source: AdbSource::AdbOption,
    };
    let token = avd_home.with_file_name("console-token");
    std::fs::write(&token, "secret").unwrap();
    Mac::new(Ok(adb), Ok(emulator.into()), &host)
        .unwrap()
        .with_console_token(token)
}

pub fn create_avd(root: &Path, name: &str) -> PathBuf {
    let content = root.join("avd").join(format!("{name}.avd"));
    std::fs::create_dir_all(&content).unwrap();
    std::fs::write(content.join("config.ini"), "a=b").unwrap();
    std::fs::write(root.join("avd").join(format!("{name}.ini")), "a=b").unwrap();
    content
}

/// An SDK with a stand-in for the emulator, and one AVD to run on it.
pub struct Sdk {
    pub android: Arc<Android>,
    pub adb_port: u16,
    pub world: Mac,
    pub store: Store,
    pub avd: String,
    pub port: u16,
    pub cancel: Cancel,
    pub root: PathBuf,
    _folder: tempfile::TempDir,
    _turn: File,
}

/// The emulator's launcher becomes the program that is the emulator.
pub const BECOMES: &str = r#"exec "$emulator" "$@""#;

impl Sdk {
    pub fn new(launcher: &str) -> Self {
        let (turn, port) = take_port();
        let (folder, root) = folder();
        let avd = format!("adbuddy-test-{}", root.file_name().unwrap().display());
        let avd = avd.replace("-.", "-");
        create_avd(&root, &avd);
        let programs = root.join("emulator/qemu/darwin-aarch64");
        std::fs::create_dir_all(&programs).unwrap();
        let emulator = programs.join("qemu-system-aarch64-headless");
        std::fs::copy(driver().get_program(), &emulator).unwrap();
        let start = root.join("emulator/emulator");
        let script = format!("#!/bin/sh\nemulator='{}'\n{launcher}\n", emulator.display());
        std::fs::write(&start, script).unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&start, mode).unwrap();
        let (android, adb_port) = Android::serve(&root);
        Self {
            android,
            adb_port,
            world: mac(Path::new("/none"), &start, adb_port, &root.join("avd")),
            store: Store::new(root.join("devices")),
            avd,
            port,
            cancel: Cancel::new().unwrap(),
            root,
            _folder: folder,
            _turn: turn,
        }
    }

    pub fn engine(&self) -> Engine<'_> {
        Engine {
            world: &self.world,
            store: self.store.clone(),
            cancel: Some(&self.cancel),
        }
    }

    pub fn acquire(&self, time: Duration, boot_limit: Duration) -> Result<Acquired, Error> {
        self.engine().acquire(&Request {
            wanted: Wanted::Avd {
                name: self.avd.clone(),
                take_running: false,
                reclaim: false,
            },
            port: Some(self.port),
            purpose: "test".into(),
            owner: Owner {
                label: None,
                worktree: None,
                host: None,
            },
            time,
            wait: Duration::ZERO,
            start: Start {
                boot_limit,
                ..Start::default()
            },
        })
    }

    pub fn record(&self) -> Option<serde_json::Value> {
        let file = self.root.join(format!("devices/leases/{}.json", self.avd));
        serde_json::from_slice(&std::fs::read(file).ok()?).ok()
    }

    pub fn log(&self) -> String {
        let logs = std::fs::read_dir(self.root.join("devices/logs")).unwrap();
        logs.map(|log| std::fs::read_to_string(log.unwrap().path()).unwrap())
            .collect()
    }
}

impl Drop for Sdk {
    fn drop(&mut self) {
        if let Some((_, pid, _)) = self.android.emulator() {
            signal(pid, libc::SIGKILL);
        }
        // Another panic here would end the other tests too.
        if std::thread::panicking() {
            let logs = std::fs::read_dir(self.root.join("devices/logs"));
            for log in logs.into_iter().flatten().flatten() {
                let text = std::fs::read_to_string(log.path());
                eprintln!("the emulator's log: {text:?}");
            }
        }
    }
}
