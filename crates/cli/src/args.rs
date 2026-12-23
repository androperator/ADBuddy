use std::path::PathBuf;
use std::time::Duration;

use clap::error::ErrorKind;
use clap::{Args, CommandFactory, Parser, Subcommand};

/// Work with Android devices from scripts and coding agents.
///
/// Every command prints one JSON object: {"protocolVersion":1,"ok":true,"data":...} or
/// {"protocolVersion":1,"ok":false,"error":{"code","message","hint","details"}}.
/// It exits with 0 on success, 1 if the operation failed and 2 if the command was wrong.
#[derive(Parser)]
#[command(name = "adbuddy", version, disable_help_subcommand = true)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// List connected phones and emulators
    Devices {
        #[command(flatten)]
        adb: AdbOptions,
    },
    /// List configured Android Virtual Devices
    Avds,
    /// Save one screen as a PNG
    Screenshot(ScreenshotArgs),
    /// Show which adbuddy this is
    Version,
    /// Show what this adbuddy can do
    Capabilities,
}

#[derive(Args)]
pub struct AdbOptions {
    /// Use this adb
    #[arg(long, value_name = "FILE", conflicts_with = "sdk")]
    pub adb: Option<PathBuf>,
    /// Use the adb in this Android SDK
    #[arg(long, value_name = "FOLDER")]
    pub sdk: Option<PathBuf>,
    /// Give up after this long, such as 10s or 2m
    #[arg(long, value_name = "TIME", value_parser = parse_time)]
    pub timeout: Option<Duration>,
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("destination").required(true).args(["output", "stdout"]))]
pub struct ScreenshotArgs {
    /// The device's serial. Default: ANDROID_SERIAL, or the only device that is ready
    #[arg(long, value_name = "SERIAL")]
    pub device: Option<String>,
    /// Save the image here
    #[arg(long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Write the image to stdout, and the JSON result to stderr
    #[arg(long)]
    pub stdout: bool,
    /// Replace the output file if it exists
    #[arg(long, requires = "output")]
    pub overwrite: bool,
    /// Capture this physical display ID instead of the default
    #[arg(long, value_name = "ID", value_parser = parse_display)]
    pub display: Option<String>,
    #[command(flatten)]
    pub adb: AdbOptions,
}

pub fn command_names() -> Vec<String> {
    Cli::command()
        .get_subcommands()
        .map(|command| command.get_name().to_owned())
        .collect()
}

/// The problem without clap's usage block, which does not suit a JSON message.
pub fn describe(error: &clap::Error) -> String {
    if matches!(
        error.kind(),
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand | ErrorKind::MissingSubcommand
    ) {
        return "Name a command.".into();
    }
    let text = error.render().to_string();
    let problem: Vec<_> = text
        .split("\n\nUsage:")
        .next()
        .unwrap_or_default()
        .split("\n\nFor more information")
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    let problem = problem.join(" ");
    problem
        .strip_prefix("error: ")
        .unwrap_or(&problem)
        .to_owned()
}

fn parse_time(text: &str) -> Result<Duration, String> {
    let expected = "expected a time above zero, such as 10s or 2m";
    let (number, unit) = text.split_at(text.len() - text.chars().last().map_or(0, char::len_utf8));
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        _ => return Err(expected.into()),
    };
    match number.parse::<u32>() {
        // An hour is far beyond any command here, and keeps clock arithmetic safe.
        Ok(number @ 1..) if u64::from(number) * seconds <= 3600 => {
            Ok(Duration::from_secs(u64::from(number) * seconds))
        }
        Ok(1..) => Err("the longest time is 60m".into()),
        _ => Err(expected.into()),
    }
}

/// Display IDs do not fit in the numbers many JSON readers use, so they stay text.
fn parse_display(text: &str) -> Result<String, String> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("expected a number".into());
    }
    Ok(text.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn reads_times() {
        assert_eq!(parse_time("10s"), Ok(Duration::from_secs(10)));
        assert_eq!(parse_time("60m"), Ok(Duration::from_secs(3600)));
        for text in [
            "",
            "s",
            "10",
            "0s",
            "-1s",
            "1h",
            "1.5s",
            "61m",
            "5é",
            "99999999999s",
        ] {
            assert!(parse_time(text).is_err(), "{text}");
        }
    }
}
