//! What each `adb` command may do under a lease.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

/// An `adb` command that may run.
#[derive(Debug, PartialEq, Eq)]
pub struct Call {
    pub rule: Rule,
    /// The device that `-s` names.
    pub device: Option<OsString>,
    /// The command and what follows it, to hand on as it is.
    pub command: Vec<OsString>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// Asks nobody.
    Local,
    /// Asks the server, but touches no device, so it needs no lease.
    Server,
    Device,
    /// Waits until the device is there.
    Wait,
    /// Would end an emulator's lease.
    PhoneOnly,
}

/// Why a command is refused whatever the caller has leased.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Why {
    /// It stands before the command, and is not `-s`.
    GlobalOption(String),
    NoSerial,
    TwoSerials,
    /// It ends or replaces the connections of everyone's devices.
    Server(String),
    /// It adds or removes devices for everyone.
    Connections(String),
    AllForwards,
    /// It could replace the key that phones know this Mac by.
    Keygen,
    Console,
    EmulatorKill,
    /// It changes how adb reaches the device, or takes it away from adb.
    Reach(String),
    /// It restarts the device or changes its system partitions.
    System(String),
    Wait(String),
    Unknown(String),
    /// A known command, but not in a form that is known to be safe.
    Arguments(String),
}

/// Reads an `adb` command line, without the program's own name.
pub fn parse(arguments: &[OsString]) -> Result<Call, Why> {
    let mut rest = arguments;
    let mut device = None;
    while let Some(option) = rest.first().filter(|first| is_global_option(first)) {
        let Some(joined) = option.as_bytes().strip_prefix(b"-s") else {
            return Err(Why::GlobalOption(shown(option)));
        };
        let serial;
        (serial, rest) = if joined.is_empty() {
            (rest.get(1).cloned(), rest.get(2..).unwrap_or_default())
        } else {
            (Some(OsString::from_vec(joined.to_vec())), &rest[1..])
        };
        let serial = serial
            .filter(|serial| !serial.is_empty())
            .ok_or(Why::NoSerial)?;
        if device.replace(serial).is_some() {
            return Err(Why::TwoSerials);
        }
    }
    let rule = match rest.split_first() {
        None => Rule::Local,
        Some((verb, arguments)) => rule(verb, arguments)?,
    };
    Ok(Call {
        rule,
        device,
        command: rest.to_vec(),
    })
}

/// `adb` also takes `--help` and `--version` as commands.
fn is_global_option(argument: &OsStr) -> bool {
    argument.as_bytes().starts_with(b"-") && argument != "--help" && argument != "--version"
}

fn rule(verb: &OsStr, arguments: &[OsString]) -> Result<Rule, Why> {
    let name = shown(verb);
    let only = |rule: Rule, expected: &[&str]| {
        if arguments == expected {
            Ok(rule)
        } else {
            Err(Why::Arguments(name.clone()))
        }
    };
    match verb.to_str().unwrap_or_default() {
        "help" | "--help" | "version" | "--version" => only(Rule::Local, &[]),
        "start-server" => only(Rule::Server, &[]),
        "devices" if arguments.is_empty() => Ok(Rule::Server),
        "devices" => only(Rule::Server, &["-l"]),

        "shell"
        | "exec-out"
        | "exec-in"
        | "logcat"
        | "push"
        | "pull"
        | "sync"
        | "install"
        | "install-multiple"
        | "install-multi-package"
        | "uninstall"
        | "bugreport"
        | "jdwp"
        | "get-state"
        | "get-serialno"
        | "get-devpath"
        | "root"
        | "unroot"
        | "reverse" => Ok(Rule::Device),
        "forward" => forward(arguments),
        "wait-for-device" if arguments.is_empty() => Ok(Rule::Wait),
        "remount" if arguments.is_empty() => Ok(Rule::Device),
        "reboot" => Ok(Rule::PhoneOnly),

        "kill-server" | "reconnect" => Err(Why::Server(name)),
        "connect" | "disconnect" | "pair" | "mdns" => Err(Why::Connections(name)),
        "keygen" => Err(Why::Keygen),
        "emu" if arguments.first().is_some_and(|first| first == "kill") => Err(Why::EmulatorKill),
        "emu" => Err(Why::Console),
        "tcpip" | "usb" | "attach" | "detach" => Err(Why::Reach(name)),
        "remount" | "sideload" | "disable-verity" | "enable-verity" => Err(Why::System(name)),
        other if other.starts_with("wait-for") => Err(Why::Wait(name)),
        _ => Err(Why::Unknown(name)),
    }
}

fn forward(arguments: &[OsString]) -> Result<Rule, Why> {
    let words: Vec<_> = arguments.iter().map(|word| word.to_str()).collect();
    let is_place = |word: &Option<&str>| word.is_none_or(|word| !word.starts_with('-'));
    match words.as_slice() {
        [Some("--list")] => Ok(Rule::Server),
        [Some("--remove-all"), ..] => Err(Why::AllForwards),
        [Some("--remove" | "--no-rebind"), places @ ..] | places
            if !places.is_empty() && places.iter().all(is_place) =>
        {
            Ok(Rule::Device)
        }
        _ => Err(Why::Arguments("forward".into())),
    }
}

/// For a message. It may be anything the caller typed.
fn shown(argument: &OsStr) -> String {
    let text: String = argument.to_string_lossy().chars().take(40).collect();
    text.escape_debug().to_string()
}

impl Why {
    pub fn message(&self) -> String {
        match self {
            Self::GlobalOption(option) => format!("`{option}` cannot be used under a lease."),
            Self::NoSerial => "`-s` needs a serial.".into(),
            Self::TwoSerials => "`-s` was given twice.".into(),
            Self::Server(verb) => {
                format!("`adb {verb}` would interrupt everyone's devices on this Mac.")
            }
            Self::Connections(verb) => {
                format!("`adb {verb}` concerns devices that you have not leased.")
            }
            Self::AllForwards => "This would remove other people's forwarded ports too.".into(),
            Self::Keygen => "This could replace the key that phones know this Mac by.".into(),
            Self::Console => "Emulator console commands cannot be used under a lease.".into(),
            Self::EmulatorKill => "This would stop the emulator without ending its lease.".into(),
            Self::Reach(verb) => format!("`adb {verb}` could make the device unreachable."),
            Self::System(verb) => {
                format!("`adb {verb}` in this form restarts the device or changes its system.")
            }
            Self::Wait(verb) => format!("`adb {verb}` cannot be used in this form."),
            Self::Unknown(verb) => format!("`adb {verb}` is not a command that adbuddy knows."),
            Self::Arguments(verb) => format!("`adb {verb}` cannot be used with these options."),
        }
    }

    pub fn hint(&self) -> &'static str {
        match self {
            Self::GlobalOption(_) | Self::NoSerial | Self::TwoSerials => {
                "Name the device with one `-s SERIAL` before the command, or leave it out to use \
                 the leased one."
            }
            Self::Server(_) => {
                "Run your command again as it is. If the server does not answer, tell the user, \
                 who can restart it when nobody needs it."
            }
            Self::Connections(_) => {
                "Run `adbuddy devices` to see what is connected. Ask the user to connect or \
                 disconnect a device."
            }
            Self::AllForwards => "Remove your own with `adb forward --remove LOCAL`.",
            Self::Console => "Use `adb shell`, or ask the user.",
            Self::EmulatorKill => "Run `adbuddy lease release --lease ID --stop`.",
            Self::Keygen | Self::Reach(_) | Self::System(_) => {
                "Ask the user to do this if you need it."
            }
            Self::Wait(_) => "Run `adb wait-for-device` on its own, and then your command.",
            Self::Unknown(_) | Self::Arguments(_) => {
                "Run `adb help` for the commands. If it is one of them, ask the user to run it."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(line: &str) -> Result<Call, Why> {
        parse(&words(line))
    }

    fn words(line: &str) -> Vec<OsString> {
        line.split_whitespace().map(OsString::from).collect()
    }

    fn rule_of(line: &str) -> Result<Rule, Why> {
        parsed(line).map(|call| call.rule)
    }

    /// So that a gap is found here, and not by someone whose command is refused.
    #[test]
    fn every_command_of_adb_is_known() {
        let help = include_str!("../../tests/fixtures/adb-help-37.0.1.txt");
        let commands = help
            .split("general commands:")
            .nth(1)
            .unwrap()
            .split("environment variables:")
            .next()
            .unwrap();
        // One space before a command, more before what explains it.
        let verbs: Vec<_> = commands
            .lines()
            .filter_map(|line| line.strip_prefix(' '))
            .filter(|line| line.starts_with(|first: char| first.is_ascii_lowercase()))
            .map(|line| line.split([' ', '[']).next().unwrap())
            .collect();
        assert!(verbs.len() > 45, "{verbs:?}");
        for verb in verbs {
            let result = rule_of(verb);
            assert!(
                !matches!(result, Err(Why::Unknown(_))),
                "{verb}: {result:?}"
            );
        }
    }

    #[test]
    fn only_commands_without_a_device_need_no_lease() {
        for line in ["", "help", "--help", "version", "--version"] {
            assert_eq!(rule_of(line), Ok(Rule::Local), "{line}");
        }
        for line in ["devices", "devices -l", "start-server", "forward --list"] {
            assert_eq!(rule_of(line), Ok(Rule::Server), "{line}");
        }
        for line in [
            "shell",
            "shell reboot -p",
            "logcat -d",
            "push a b",
            "install -r a.apk",
            "forward tcp:1 tcp:2",
            "forward --no-rebind tcp:1 tcp:2",
            "forward --remove tcp:1",
            "reverse --remove-all",
            "remount",
            "root",
        ] {
            assert_eq!(rule_of(line), Ok(Rule::Device), "{line}");
        }
        assert_eq!(rule_of("wait-for-device"), Ok(Rule::Wait));
        assert_eq!(rule_of("reboot bootloader"), Ok(Rule::PhoneOnly));
    }

    #[test]
    fn refuses_what_could_harm_others_or_is_not_known() {
        let verb = |line: &str| line.split(' ').next().unwrap().to_owned();
        for (line, why) in [
            ("kill-server", Why::Server as fn(String) -> Why),
            ("reconnect offline", Why::Server),
            ("connect 10.0.0.1", Why::Connections),
            ("disconnect", Why::Connections),
            ("tcpip 5555", Why::Reach),
            ("remount -R", Why::System),
            ("wait-for-device shell true", Why::Wait),
            ("wait-for-usb-device", Why::Wait),
            ("wait-for-disconnect", Why::Wait),
            ("server nodaemon", Why::Unknown),
            ("track-devices", Why::Unknown),
            ("SHELL", Why::Unknown),
            ("forward", Why::Arguments),
            ("forward --remove", Why::Arguments),
            ("forward --no-rebind --remove-all", Why::Arguments),
            ("devices -x", Why::Arguments),
            ("start-server --one-device usb", Why::Arguments),
        ] {
            assert_eq!(rule_of(line), Err(why(verb(line))), "{line}");
        }
        assert_eq!(rule_of("forward --remove-all"), Err(Why::AllForwards));
        assert_eq!(rule_of("keygen key"), Err(Why::Keygen));
        assert_eq!(rule_of("emu kill"), Err(Why::EmulatorKill));
        assert_eq!(rule_of("emu geo fix 1 2"), Err(Why::Console));
        for option in [
            "-a",
            "-d",
            "-e",
            "-t",
            "-H",
            "-P",
            "-L",
            "-",
            "--",
            "--exit-on-write-error",
        ] {
            let line = format!("-s A {option} 1 shell");
            assert_eq!(rule_of(&line), Err(Why::GlobalOption(option.into())));
        }
    }

    #[test]
    fn reads_the_device_and_hands_on_the_rest() {
        let call = parsed("-s emulator-5554 shell -s x -t").unwrap();
        assert_eq!(call.device, Some("emulator-5554".into()));
        assert_eq!(call.command, words("shell -s x -t"));
        assert_eq!(parsed("-sABC logcat").unwrap().device, Some("ABC".into()));
        assert_eq!(parsed("logcat").unwrap().device, None);
        assert_eq!(parsed("-s A -s A logcat"), Err(Why::TwoSerials));
        assert_eq!(parsed("-s"), Err(Why::NoSerial));
        assert_eq!(parse(&["-s".into(), "".into()]), Err(Why::NoSerial));

        let odd = OsString::from_vec(vec![b'a', 0xff]);
        let line = [
            "-s".into(),
            odd.clone(),
            "push".into(),
            odd.clone(),
            "/x".into(),
        ];
        let call = parse(&line).unwrap();
        assert_eq!((call.device, &call.command[1]), (Some(odd.clone()), &odd));
        assert!(matches!(parse(&[odd]), Err(Why::Unknown(_))));
    }
}
