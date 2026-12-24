//! Talks to a running adb server and to an emulator's console directly.
//!
//! Nothing here starts an adb server, and each call has one deadline for everything it
//! does, so a server that keeps sending without finishing cannot hold the caller.

use std::io::{self, Read};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::host;
use crate::process::{Cancel, Stopped, wait_until_ready, write_all};

type Result<T> = std::result::Result<T, Stopped>;

/// More than any reply this program asks for.
const REPLY_LIMIT: usize = 4 * 1024 * 1024;

/// A console's replies are a few short lines.
const CONSOLE_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub serial: String,
    /// `device`, or another state such as `offline`.
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub exit_code: u8,
}

/// Every device the adb server on `port` lists.
pub fn devices(port: u16, deadline: Instant, cancel: Option<&Cancel>) -> Result<Vec<Listed>> {
    let mut server = Connection::open(port, deadline, cancel)?;
    server.request("host:devices")?;
    let length = server.hex_length()?;
    let list = server.exactly(length)?;
    // A device found over Wi-Fi may have spaces in its serial.
    Ok(String::from_utf8_lossy(&list)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let (serial, state) = line.split_once('\t').unwrap_or((line, ""));
            let state = state.trim();
            Listed {
                serial: serial.into(),
                state: if state.is_empty() { "unknown" } else { state }.into(),
            }
        })
        .collect())
}

/// The version of the server on `port`, which adb replaces if it differs from its own.
pub fn server_version(port: u16, deadline: Instant, cancel: Option<&Cancel>) -> Result<u32> {
    let mut server = Connection::open(port, deadline, cancel)?;
    server.request("host:version")?;
    let length = server.hex_length()?;
    let digits = server.exactly(length)?;
    std::str::from_utf8(&digits)
        .ok()
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .ok_or_else(|| failed("the adb server sent an invalid version"))
}

/// Runs a command in the device's shell and waits for its exit status.
///
/// Stopping early does not stop a command that the device has already started.
pub fn shell(
    port: u16,
    serial: &str,
    command: &str,
    deadline: Instant,
    cancel: Option<&Cancel>,
) -> Result<ShellOutput> {
    let mut server = Connection::open(port, deadline, cancel)?;
    server.request(&format!("host:transport:{serial}"))?;
    server.shell(command)
}

/// As [`shell`], and says which connection of the device ran the command. The server gives a
/// device a new number whenever it connects, so the number never means another device.
pub fn shell_with_transport(
    port: u16,
    serial: &str,
    command: &str,
    deadline: Instant,
    cancel: Option<&Cancel>,
) -> Result<(u64, ShellOutput)> {
    let mut server = Connection::open(port, deadline, cancel)?;
    server.request(&format!("host:tport:serial:{serial}"))?;
    let number = server.exactly(8)?;
    let number = u64::from_le_bytes(number.try_into().expect("eight bytes"));
    Ok((number, server.shell(command)?))
}

/// An emulator's console, which works even while adb lists the emulator as offline.
pub struct Console<'a> {
    pub port: u16,
    /// Holds the password the emulator writes when it starts.
    pub token_file: Option<PathBuf>,
    pub deadline: Instant,
    pub cancel: Option<&'a Cancel>,
}

impl<'a> Console<'a> {
    pub fn new(port: u16, deadline: Instant, cancel: Option<&'a Cancel>) -> Self {
        Self {
            port,
            token_file: host::account_home().map(|home| home.join(".emulator_console_auth_token")),
            deadline,
            cancel,
        }
    }

    /// The name of the AVD it runs.
    pub fn avd_name(&self) -> Result<String> {
        let mut console = self.open()?;
        console
            .command("avd name")?
            .iter()
            .map(|line| line.trim())
            .find(|line| !line.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| failed("the console returned no AVD name"))
    }

    /// Tells the emulator to stop. It may still be running when this returns.
    pub fn kill(&self) -> Result<()> {
        self.open()?.command("kill").map(drop)
    }

    fn open(&self) -> Result<Connection<'a>> {
        let mut console = Connection::open(self.port, self.deadline, self.cancel)?;
        console.console_reply()?;
        // Read after the banner, because the emulator writes the file as it starts.
        let token = match &self.token_file {
            Some(file) => std::fs::read_to_string(file)
                .map_err(|error| failed(format!("cannot read {}: {error}", file.display())))?,
            None => String::new(),
        };
        if !token.trim().is_empty() {
            console.command(&format!("auth {}", token.trim()))?;
        }
        Ok(console)
    }
}

struct Connection<'a> {
    stream: TcpStream,
    received: Vec<u8>,
    deadline: Instant,
    cancel: Option<&'a Cancel>,
}

impl<'a> Connection<'a> {
    fn open(port: u16, deadline: Instant, cancel: Option<&'a Cancel>) -> Result<Self> {
        let left = deadline.saturating_duration_since(Instant::now());
        if left < Duration::from_millis(1) {
            return Err(Stopped::TimedOut);
        }
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let stream = TcpStream::connect_timeout(&address, left).map_err(|error| {
            if error.kind() == io::ErrorKind::TimedOut {
                Stopped::TimedOut
            } else {
                Stopped::Failed(error)
            }
        })?;
        Ok(Self {
            stream,
            received: Vec::new(),
            deadline,
            cancel,
        })
    }

    fn send(&self, bytes: &[u8]) -> Result<()> {
        write_all(self.stream.as_fd(), bytes, self.deadline, self.cancel)
    }

    /// Reads what has arrived, waiting for something if need be.
    fn receive(&mut self) -> Result<()> {
        wait_until_ready(
            self.stream.as_fd(),
            libc::POLLIN,
            self.deadline,
            self.cancel,
        )?;
        let mut buffer = [0; 16 * 1024];
        match self.stream.read(&mut buffer) {
            Ok(0) => Err(failed("the connection closed early")),
            Ok(count) => {
                self.received.extend(&buffer[..count]);
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(error) => Err(Stopped::Failed(error)),
        }
    }

    fn exactly(&mut self, length: usize) -> Result<Vec<u8>> {
        while self.received.len() < length {
            self.receive()?;
        }
        Ok(self.received.drain(..length).collect())
    }

    /// Four hex digits, as adb writes lengths.
    fn hex_length(&mut self) -> Result<usize> {
        let digits = self.exactly(4)?;
        std::str::from_utf8(&digits)
            .ok()
            .and_then(|digits| usize::from_str_radix(digits, 16).ok())
            .ok_or_else(|| failed("the adb server sent an invalid length"))
    }

    fn request(&mut self, text: &str) -> Result<()> {
        if text.len() > 0xffff {
            return Err(failed("the command is too long for adb"));
        }
        self.send(format!("{:04x}{text}", text.len()).as_bytes())?;
        match self.exactly(4)?.as_slice() {
            b"OKAY" => Ok(()),
            b"FAIL" => {
                let length = self.hex_length()?;
                let reason = self.exactly(length)?;
                Err(failed(String::from_utf8_lossy(&reason)))
            }
            _ => Err(failed("the adb server sent an unknown reply")),
        }
    }

    /// Runs a command on the device that this connection was switched to.
    fn shell(&mut self, command: &str) -> Result<ShellOutput> {
        self.request(&format!("shell,v2,raw:{command}"))?;
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        loop {
            let header = self.exactly(5)?;
            let length = u32::from_le_bytes([header[1], header[2], header[3], header[4]]) as usize;
            if stdout.len() + stderr.len() + length > REPLY_LIMIT {
                return Err(failed("the command wrote too much"));
            }
            let data = self.exactly(length)?;
            match header[0] {
                1 => stdout.extend(data),
                2 => stderr.extend(data),
                3 => {
                    let exit_code = *data
                        .first()
                        .ok_or_else(|| failed("it sent no exit status"))?;
                    return Ok(ShellOutput {
                        stdout,
                        stderr,
                        exit_code,
                    });
                }
                _ => {}
            }
        }
    }

    fn command(&mut self, command: &str) -> Result<Vec<String>> {
        self.send(format!("{command}\r\n").as_bytes())?;
        self.console_reply()
    }

    /// Reads lines up to the one that says how it went.
    fn console_reply(&mut self) -> Result<Vec<String>> {
        let mut lines = Vec::new();
        let mut size = 0;
        loop {
            while let Some(end) = self.received.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.received.drain(..=end).collect();
                size += line.len();
                let line = String::from_utf8_lossy(&line).trim().to_owned();
                // An AVD's name may start with the same letters.
                let is = |word: &str| {
                    line.strip_prefix(word)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
                };
                if is("OK") {
                    return Ok(lines);
                }
                if is("KO") {
                    return Err(failed(format!("the console replied {line}")));
                }
                lines.push(line);
            }
            if size + self.received.len() > CONSOLE_LIMIT {
                return Err(failed("the console wrote too much"));
            }
            self.receive()?;
        }
    }
}

fn failed(message: impl Into<String>) -> Stopped {
    Stopped::Failed(io::Error::other(message.into()))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use super::*;

    const LONG: Duration = Duration::from_secs(20);

    /// Serves one connection, and returns the port.
    fn serve(answer: impl FnOnce(TcpStream) + Send + 'static) -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || answer(listener.accept().unwrap().0));
        port
    }

    fn read_request(stream: &mut TcpStream) -> String {
        let mut length = [0; 4];
        stream.read_exact(&mut length).unwrap();
        let length = usize::from_str_radix(std::str::from_utf8(&length).unwrap(), 16).unwrap();
        let mut text = vec![0; length];
        stream.read_exact(&mut text).unwrap();
        String::from_utf8(text).unwrap()
    }

    fn packet(id: u8, data: &[u8]) -> Vec<u8> {
        [&[id], &(data.len() as u32).to_le_bytes()[..], data].concat()
    }

    fn reason<T: std::fmt::Debug>(result: Result<T>) -> String {
        match result {
            Err(Stopped::Failed(error)) => error.to_string(),
            other => panic!("expected a failure, got {other:?}"),
        }
    }

    #[test]
    fn lists_devices_including_serials_with_spaces() {
        let port = serve(|mut stream| {
            assert_eq!(read_request(&mut stream), "host:devices");
            let list = "R5CTEST0001\tdevice\nadb-R5 (2)._adb-tls-connect._tcp\toffline\n";
            write!(stream, "OKAY{:04x}{list}", list.len()).unwrap();
        });
        let listed = |serial: &str, state: &str| Listed {
            serial: serial.into(),
            state: state.into(),
        };
        assert_eq!(
            devices(port, Instant::now() + LONG, None).unwrap(),
            [
                listed("R5CTEST0001", "device"),
                listed("adb-R5 (2)._adb-tls-connect._tcp", "offline")
            ]
        );
    }

    #[test]
    fn an_empty_list_is_not_a_failure_but_a_dropped_connection_is() {
        let port = serve(|mut stream| {
            read_request(&mut stream);
            stream.write_all(b"OKAY0000").unwrap();
        });
        assert_eq!(devices(port, Instant::now() + LONG, None).unwrap(), []);
        let port = serve(|mut stream| {
            read_request(&mut stream);
            stream.write_all(b"OKAY00ffemulator-5554").unwrap();
        });
        let result = devices(port, Instant::now() + LONG, None);
        assert!(reason(result).contains("closed early"));
    }

    #[test]
    fn runs_a_shell_command() {
        let port = serve(|mut stream| {
            assert_eq!(read_request(&mut stream), "host:transport:emulator-5554");
            stream.write_all(b"OKAY").unwrap();
            assert_eq!(read_request(&mut stream), "shell,v2,raw:echo é");
            let reply = [
                b"OKAY".to_vec(),
                packet(1, b"one "),
                packet(2, b"warning"),
                packet(1, b"two"),
                packet(3, &[7]),
            ]
            .concat();
            // In pieces, so that nothing depends on how it arrives.
            for piece in reply.chunks(3) {
                stream.write_all(piece).unwrap();
                stream.flush().unwrap();
            }
        });
        let output = shell(port, "emulator-5554", "echo é", Instant::now() + LONG, None).unwrap();
        assert_eq!(
            output,
            ShellOutput {
                stdout: b"one two".to_vec(),
                stderr: b"warning".to_vec(),
                exit_code: 7
            }
        );
    }

    #[test]
    fn says_which_connection_of_the_device_ran_a_command() {
        let port = serve(|mut stream| {
            assert_eq!(read_request(&mut stream), "host:tport:serial:emulator-5554");
            stream.write_all(b"OKAY\x76\x01\0\0\0\0\0\0").unwrap();
            assert_eq!(read_request(&mut stream), "shell,v2,raw:true");
            let reply = [b"OKAY".to_vec(), packet(1, b"out"), packet(3, &[0])];
            stream.write_all(&reply.concat()).unwrap();
        });
        let limit = Instant::now() + LONG;
        let (number, output) =
            shell_with_transport(port, "emulator-5554", "true", limit, None).unwrap();
        assert_eq!((number, output.stdout), (0x176, b"out".to_vec()));
    }

    #[test]
    fn reads_the_server_s_version() {
        for (reply, expected) in [("OKAY00040029", Some(41)), ("OKAY0004+0x9", None)] {
            let port = serve(move |mut stream| {
                assert_eq!(read_request(&mut stream), "host:version");
                stream.write_all(reply.as_bytes()).unwrap();
            });
            let version = server_version(port, Instant::now() + LONG, None);
            assert_eq!(version.ok(), expected);
        }
    }

    #[test]
    fn a_shell_command_cut_off_has_no_exit_status() {
        let port = serve(|mut stream| {
            read_request(&mut stream);
            stream.write_all(b"OKAY").unwrap();
            read_request(&mut stream);
            stream.write_all(b"OKAY").unwrap();
            stream.write_all(&packet(1, b"partial")).unwrap();
        });
        let result = shell(port, "emulator-5554", "true", Instant::now() + LONG, None);
        assert!(reason(result).contains("closed early"));
    }

    #[test]
    fn reports_what_the_server_refused() {
        let port = serve(|mut stream| {
            read_request(&mut stream);
            stream.write_all(b"FAIL0010device not found").unwrap();
        });
        let result = shell(port, "emulator-5554", "true", Instant::now() + LONG, None);
        assert_eq!(reason(result), "device not found");
    }

    #[test]
    fn a_server_that_never_finishes_is_given_up_on() {
        type Run = fn(u16, Instant) -> Result<()>;
        let runs: [(&'static [u8], Run); 3] = [
            (b"OKAYffff", |port, by| devices(port, by, None).map(drop)),
            (b"OKAYOKAY\x01\x00\x10\x00\x00", |port, by| {
                shell(port, "emulator-5554", "true", by, None).map(drop)
            }),
            (b"", |port, by| {
                Console {
                    port,
                    token_file: None,
                    deadline: by,
                    cancel: None,
                }
                .avd_name()
                .map(drop)
            }),
        ];
        for (start, run) in runs {
            let port = serve(move |mut stream| {
                let _ = stream.write_all(start);
                while stream.write_all(b"x").is_ok() {
                    std::thread::sleep(Duration::from_millis(50));
                }
            });
            let begun = Instant::now();
            let result = run(port, begun + Duration::from_millis(300));
            assert!(matches!(result, Err(Stopped::TimedOut)), "{result:?}");
            assert!(begun.elapsed() < Duration::from_secs(10));
        }
    }

    #[test]
    fn a_reply_without_end_is_refused() {
        let port = serve(|mut stream| {
            read_request(&mut stream);
            stream.write_all(b"OKAY").unwrap();
            read_request(&mut stream);
            stream.write_all(b"OKAY\x01\xff\xff\xff\xff").unwrap();
            let _ = stream.read_to_end(&mut Vec::new());
        });
        let result = shell(port, "emulator-5554", "yes", Instant::now() + LONG, None);
        assert!(reason(result).contains("too much"));

        let port = serve(|mut stream| while stream.write_all(&[b'x'; 65536]).is_ok() {});
        let console = Console {
            port,
            token_file: None,
            deadline: Instant::now() + LONG,
            cancel: None,
        };
        assert!(reason(console.avd_name()).contains("too much"));
    }

    #[test]
    fn cancel_ends_a_wait() {
        let port = serve(|mut stream| {
            // Stays open until the client leaves.
            let _ = stream.read_to_end(&mut Vec::new());
        });
        let cancel = Cancel::new().unwrap();
        cancel.request();
        let result = devices(port, Instant::now() + LONG, Some(&cancel));
        assert!(matches!(result, Err(Stopped::Canceled)), "{result:?}");
    }

    /// Answers like an emulator console and returns what was asked.
    fn console(name: &'static str) -> (u16, std::sync::mpsc::Receiver<String>) {
        let (sender, asked) = std::sync::mpsc::channel();
        let port = serve(move |mut stream| {
            stream
                .write_all(b"Android Console: type 'help' for a list of commands\r\nOK\r\n")
                .unwrap();
            for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                let Ok(line) = line else { return };
                let reply = match line.as_str() {
                    "avd name" => format!("{name}\r\nOK\r\n"),
                    "auth wrong" => "KO: authentication failed\r\n".into(),
                    _ => "OK\r\n".into(),
                };
                let _ = sender.send(line);
                if stream.write_all(reply.as_bytes()).is_err() {
                    return;
                }
            }
        });
        (port, asked)
    }

    fn token(text: &str) -> (tempfile::TempDir, PathBuf) {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("token");
        std::fs::write(&file, text).unwrap();
        (folder, file)
    }

    fn with_token(port: u16, file: PathBuf) -> Console<'static> {
        Console {
            port,
            token_file: Some(file),
            deadline: Instant::now() + LONG,
            cancel: None,
        }
    }

    #[test]
    fn reads_avd_names_that_look_like_a_status() {
        for name in ["Pixel_9", "OKTest", "KOala"] {
            let (port, asked) = console(name);
            let (_folder, file) = token("secret\n");
            assert_eq!(with_token(port, file).avd_name().unwrap(), name);
            assert_eq!(
                asked.iter().collect::<Vec<_>>(),
                ["auth secret", "avd name"]
            );
        }
    }

    #[test]
    fn stops_an_emulator() {
        let (port, asked) = console("Pixel_9");
        let (_folder, file) = token("");
        with_token(port, file).kill().unwrap();
        assert_eq!(asked.iter().collect::<Vec<_>>(), ["kill"]);
    }

    #[test]
    fn nothing_is_asked_of_a_console_that_refuses_the_password() {
        let (port, asked) = console("Pixel_9");
        let (_folder, file) = token("wrong");
        let result = with_token(port, file).kill();
        assert!(reason(result).contains("authentication failed"));
        assert_eq!(asked.iter().collect::<Vec<_>>(), ["auth wrong"]);
    }
}
