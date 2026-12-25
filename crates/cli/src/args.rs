use std::path::PathBuf;
use std::time::Duration;

use adbuddy_core::logcat::Since;
use clap::error::ErrorKind;
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};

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
        /// Keep running, and print the whole list again after each change, until stdin closes
        #[arg(long, conflicts_with = "timeout")]
        watch: bool,
        #[command(flatten)]
        adb: AdbOptions,
    },
    /// List configured Android Virtual Devices
    Avds {
        /// Also say how much room each takes on the disk
        #[arg(long)]
        storage: bool,
    },
    /// Save one screen as a PNG
    Screenshot(ScreenshotArgs),
    /// Show a device in a window, and control it from there
    Mirror(MirrorArgs),
    /// Record the screen as video, for up to three minutes
    Record(RecordArgs),
    /// Install an APK, or update the app if an older version is there
    Install(InstallArgs),
    /// Start, stop, clear or remove an app
    #[command(subcommand)]
    App(App),
    /// Open a link in the app that takes it
    OpenLink(OpenLinkArgs),
    /// Show a device's Android version and screen, or change its settings
    #[command(subcommand)]
    Device(DeviceCommand),
    /// Read a device's log
    Logcat(LogcatArgs),
    /// Start, stop, create and delete emulators
    #[command(subcommand)]
    Emulator(Emulator),
    /// Show one app in a window of its own, on a Mac with Apple silicon
    #[command(subcommand, name = "droidsim")]
    DroidSim(DroidSimCommand),
    /// Show Android Auto as a car does, on a Mac
    #[command(subcommand)]
    HeadUnit(HeadUnit),
    /// Reserve phones and emulators on a Mac with Apple silicon
    #[command(subcommand)]
    Lease(Lease),
    /// Make `adb` refuse devices that you have not leased
    #[command(subcommand)]
    Guard(Guard),
    /// Show or change how captures are made for the Mac app and for agents that use `mcp`
    Settings {
        #[command(subcommand)]
        change: Option<SettingsCommand>,
    },
    /// Serve coding agents over the Model Context Protocol, on stdin and stdout
    Mcp(SdkOptions),
    /// Show which adbuddy this is
    Version,
    /// Show what this adbuddy can do
    Capabilities,
}

#[derive(Args)]
pub struct SdkOptions {
    /// Use this adb
    #[arg(long, value_name = "FILE")]
    pub adb: Option<PathBuf>,
    /// Use the programs in this Android SDK
    #[arg(long, value_name = "FOLDER")]
    pub sdk: Option<PathBuf>,
}

#[derive(Args)]
pub struct AdbOptions {
    #[command(flatten)]
    pub sdk: SdkOptions,
    /// Give up after this long, such as 10s or 2m
    #[arg(long, value_name = "TIME", value_parser = parse_time)]
    pub timeout: Option<Duration>,
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("destination").required(true).args(["output", "stdout", "folder"]))]
pub struct ScreenshotArgs {
    #[command(flatten)]
    pub device: DeviceChoice,
    /// Save the image here
    #[arg(long, value_name = "FILE")]
    pub output: Option<PathBuf>,
    /// Write the image to stdout, and the JSON result to stderr
    #[arg(long)]
    pub stdout: bool,
    /// Save the image in this folder, under a name made of the device and the time
    #[arg(long, value_name = "FOLDER")]
    pub folder: Option<PathBuf>,
    /// Draw the device around the image
    #[arg(long, conflicts_with_all = ["output", "stdout"])]
    pub frame: bool,
    /// Also save the image without the frame
    #[arg(long, requires = "frame", conflicts_with_all = ["output", "stdout"])]
    pub original: bool,
    /// Write the Android version and API level on the image
    #[arg(long, conflicts_with_all = ["output", "stdout"])]
    pub label: bool,
    /// Also save a copy of half the width and height
    #[arg(long, conflicts_with_all = ["output", "stdout"])]
    pub half_size: bool,
    /// Replace the output file if it exists
    #[arg(long, conflicts_with_all = ["stdout", "folder"])]
    pub overwrite: bool,
    /// Capture this physical display ID instead of the default
    #[arg(long, value_name = "ID", value_parser = parse_display)]
    pub display: Option<String>,
    #[command(flatten)]
    pub adb: AdbOptions,
}

#[derive(Args)]
pub struct MirrorArgs {
    #[command(flatten)]
    pub device: DeviceChoice,
    /// Only show it. This needs no lease
    #[arg(long, conflicts_with_all = ["lease", "ignore_lease"])]
    pub view_only: bool,
    #[command(flatten)]
    pub lease: LeaseUse,
    #[command(flatten)]
    pub sdk: SdkOptions,
}

#[derive(Args)]
pub struct RecordArgs {
    #[command(flatten)]
    pub device: DeviceChoice,
    /// Save the recording in this folder, under a name made of the device and the time
    #[arg(long, value_name = "FOLDER")]
    pub folder: PathBuf,
    /// Megabits per second, from 1 to 200
    #[arg(long, value_name = "MBPS", default_value_t = 8,
        value_parser = clap::value_parser!(u32).range(1..=200))]
    pub bit_rate: u32,
    /// Percent of the screen's own size: 100, 75, 50 or 25
    #[arg(long, value_name = "PERCENT", default_value_t = 100, value_parser = parse_scale)]
    pub scale: u32,
    /// End by itself after this long, such as 10s. At most 3m
    #[arg(long, value_name = "TIME", default_value = "3m", value_parser = parse_recording_time)]
    pub time_limit: Duration,
    /// Also save each clip with the device drawn around it
    #[arg(long)]
    pub frame: bool,
    /// Write the Android version and API level on the framed copy
    #[arg(long, requires = "frame")]
    pub label: bool,
    /// Show a dot where the screen is touched. If the device is leased, this needs the lease
    #[arg(long)]
    pub show_taps: bool,
    #[command(flatten)]
    pub lease: LeaseUse,
    #[command(flatten)]
    pub sdk: SdkOptions,
}

#[derive(Args)]
pub struct InstallArgs {
    /// The .apk file
    #[arg(value_name = "FILE")]
    pub file: PathBuf,
    /// Open the app afterwards
    #[arg(long)]
    pub open: bool,
    /// Give up after this long, such as 2m. Default: 10m
    #[arg(long, value_name = "TIME", value_parser = parse_time)]
    pub timeout: Option<Duration>,
    #[command(flatten)]
    pub target: ChangeOptions,
}

#[derive(Args)]
pub struct OpenLinkArgs {
    /// Such as https://example.com or myapp://page, in quotes
    #[arg(value_name = "URI", value_parser = parse_link)]
    pub link: String,
    /// Only in this app
    #[arg(long, value_name = "PACKAGE", value_parser = parse_package)]
    pub package: Option<String>,
    #[command(flatten)]
    pub target: ChangeOptions,
}

#[derive(Subcommand)]
pub enum DeviceCommand {
    /// Show the Android version, the language and the screens
    Show {
        #[command(flatten)]
        device: DeviceChoice,
        #[command(flatten)]
        adb: AdbOptions,
    },
    /// Change a setting
    #[command(subcommand)]
    Set(DeviceSetting),
    /// Open Android's Settings on the device
    OpenSettings(ChangeOptions),
}

#[derive(Subcommand)]
pub enum DeviceSetting {
    /// Android's dark theme
    DarkTheme {
        value: OnOffToggle,
        #[command(flatten)]
        target: ChangeOptions,
    },
    /// How people go back and home
    Navigation {
        value: NavigationKind,
        #[command(flatten)]
        target: ChangeOptions,
    },
    /// Outlines around everything on the screen
    LayoutBounds {
        value: Switch,
        #[command(flatten)]
        target: ChangeOptions,
    },
    /// Bars that show how long each frame took to draw
    GpuBars {
        value: Switch,
        #[command(flatten)]
        target: ChangeOptions,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum OnOffToggle {
    On,
    Off,
    /// Whichever it is not now
    Toggle,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum NavigationKind {
    Gestures,
    /// Three buttons
    Buttons,
}

#[derive(Subcommand)]
pub enum App {
    /// Show which app is in front
    Current {
        #[command(flatten)]
        device: DeviceChoice,
        #[command(flatten)]
        adb: AdbOptions,
    },
    /// Start an app as its icon does
    Start(AppArgs),
    /// Stop an app at once
    Stop(AppArgs),
    /// Stop an app and start it again
    Restart(AppArgs),
    /// Delete all of an app's data on the device
    Clear {
        #[command(flatten)]
        app: AppArgs,
        /// Start it again afterwards
        #[arg(long)]
        restart: bool,
    },
    /// Remove an app with its data
    Uninstall {
        /// The app's package, such as com.example.app
        #[arg(value_name = "PACKAGE", value_parser = parse_package)]
        package: String,
        #[command(flatten)]
        target: ChangeOptions,
    },
}

#[derive(Args)]
pub struct AppArgs {
    #[command(flatten)]
    pub which: Which,
    #[command(flatten)]
    pub target: ChangeOptions,
}

#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct Which {
    /// The app's package, such as com.example.app
    #[arg(value_name = "PACKAGE", value_parser = parse_package)]
    pub package: Option<String>,
    /// Whichever app is in front
    #[arg(long)]
    pub foreground: bool,
}

#[derive(Subcommand)]
pub enum SettingsCommand {
    /// Change the settings that are named, and leave the others alone
    Set(SettingsArgs),
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("changes").required(true).multiple(true))]
pub struct SettingsArgs {
    /// Where captures are saved, or `default` for Screenshots in your home folder
    #[arg(long, group = "changes", value_name = "FOLDER")]
    pub folder: Option<PathBuf>,
    /// Draw the device around screenshots
    #[arg(long, group = "changes", value_name = "ON|OFF", value_parser = parse_switch)]
    pub screenshot_frame: Option<bool>,
    /// Also save framed screenshots without the frame
    #[arg(long, group = "changes", value_name = "ON|OFF", value_parser = parse_switch)]
    pub screenshot_keep_original: Option<bool>,
    /// Also save a copy of half the width and height
    #[arg(long, group = "changes", value_name = "ON|OFF", value_parser = parse_switch)]
    pub screenshot_half_size: Option<bool>,
    /// Write the Android version on screenshots and on framed recordings
    #[arg(long, group = "changes", value_name = "ON|OFF", value_parser = parse_switch)]
    pub screenshot_label: Option<bool>,
    /// Megabits per second, from 1 to 200
    #[arg(long, group = "changes", value_name = "MBPS",
        value_parser = clap::value_parser!(u32).range(1..=200))]
    pub recording_bit_rate: Option<u32>,
    /// Percent of the screen's own size: 100, 75, 50 or 25
    #[arg(long, group = "changes", value_name = "PERCENT", value_parser = parse_scale)]
    pub recording_scale: Option<u32>,
    /// Show a dot where the screen is touched
    #[arg(long, group = "changes", value_name = "ON|OFF", value_parser = parse_switch)]
    pub recording_show_taps: Option<bool>,
    /// Also save each clip with the device drawn around it
    #[arg(long, group = "changes", value_name = "ON|OFF", value_parser = parse_switch)]
    pub recording_frame: Option<bool>,
}

#[derive(Args)]
pub struct DeviceChoice {
    /// The device's serial. Default: ANDROID_SERIAL, or the only device that is ready
    #[arg(long, value_name = "SERIAL")]
    pub device: Option<String>,
    /// Refuse if another connection has this serial now. `adbuddy devices` has the number
    #[arg(long, value_name = "N", requires = "device", value_parser = parse_transport_id)]
    pub transport_id: Option<String>,
}

/// For commands that change a device which somebody else may have leased.
#[derive(Args)]
pub struct LeaseUse {
    /// Your lease on the device. Default: ADBUDDY_LEASE
    #[arg(long, value_name = "ID", value_parser = parse_lease)]
    pub lease: Option<String>,
    /// Go ahead whoever has the device. Only for a person who was asked
    #[arg(long, conflicts_with = "lease")]
    pub ignore_lease: bool,
}

#[derive(Subcommand)]
pub enum Emulator {
    /// Start an AVD, and wait until Android on it is up
    Start(StartArgs),
    /// Stop an emulator that nobody has leased
    Stop(StopArgs),
    /// Create an AVD
    Create(CreateArgs),
    /// Delete an AVD that is not running, with everything on it
    Delete {
        /// The AVD's name
        #[arg(value_name = "NAME", value_parser = parse_text)]
        name: String,
        #[command(flatten)]
        sdk: SdkOptions,
    },
    /// List the system images for `create`
    Images {
        /// Leave out those that would have to be downloaded
        #[arg(long)]
        installed: bool,
        #[command(flatten)]
        tools: ToolOptions,
    },
    /// Download a system image
    InstallImage {
        /// The image's ID, as `images` lists it
        #[arg(value_name = "ID", value_parser = parse_image)]
        image: String,
        /// Accept the licenses of the Android SDK
        #[arg(long)]
        accept_licenses: bool,
        #[command(flatten)]
        tools: ToolOptions,
    },
    /// List the device profiles for `create`
    Profiles {
        #[command(flatten)]
        tools: ToolOptions,
    },
}

#[derive(Subcommand)]
pub enum DroidSimCommand {
    /// List the devices that a window can look like
    Profiles,
    /// Open an APK in a window, and wait until that closes
    Open {
        /// The .apk file
        #[arg(value_name = "FILE")]
        file: PathBuf,
        /// The device to look like, as `profiles` lists it
        #[arg(long, value_name = "NAME", default_value = "phone", value_parser = parse_droidsim_profile)]
        profile: String,
        /// Read the APK with the build tools of this Android SDK
        #[arg(long, value_name = "FOLDER")]
        sdk: Option<PathBuf>,
    },
    /// Close a window
    Stop {
        /// Its name, as `open` prints it and `adbuddy devices` lists it
        #[arg(value_name = "INSTANCE", value_parser = parse_instance)]
        instance: String,
    },
}

/// Neither may look like an option to DroidSim.
fn parse_droidsim_profile(text: &str) -> Result<String, String> {
    let text = parse_text(text)?;
    if text.starts_with('-') {
        return Err("a profile's name does not start with a dash".into());
    }
    Ok(text)
}

fn parse_instance(text: &str) -> Result<String, String> {
    if !adbuddy_core::droidsim::is_instance(text) {
        return Err("take the name from `adbuddy devices`".into());
    }
    Ok(text.to_owned())
}

#[derive(Subcommand)]
pub enum HeadUnit {
    /// Show whether the head unit is installed, and whether a phone is ready for it
    Status {
        /// Also look at Android Auto on this phone or emulator
        #[arg(long, value_name = "SERIAL")]
        device: Option<String>,
        /// Refuse if another connection has this serial now
        #[arg(long, value_name = "N", requires = "device", value_parser = parse_transport_id)]
        transport_id: Option<String>,
        #[command(flatten)]
        adb: AdbOptions,
    },
    /// Download the head unit into the Android SDK
    Install {
        /// Accept the licenses of the Android SDK
        #[arg(long)]
        accept_licenses: bool,
        #[command(flatten)]
        tools: ToolOptions,
    },
    /// Open what gets the phone ready, on the phone
    Open {
        page: HeadUnitPage,
        #[command(flatten)]
        target: ChangeOptions,
    },
    /// Show the head unit in a window, until that closes
    Start(ChangeOptions),
}

#[derive(Clone, Copy, ValueEnum)]
pub enum HeadUnitPage {
    /// Android Auto's settings, where its head unit server is started
    Settings,
    /// Android Auto in Google Play, to install or update it
    Store,
}

#[derive(Args)]
pub struct ChangeOptions {
    #[command(flatten)]
    pub device: DeviceChoice,
    #[command(flatten)]
    pub lease: LeaseUse,
    #[command(flatten)]
    pub sdk: SdkOptions,
}

#[derive(Args)]
pub struct LogcatArgs {
    #[command(flatten)]
    pub device: DeviceChoice,
    /// At most this many past entries, the newest. 0 only shows new ones
    #[arg(long, value_name = "N", default_value_t = 500, value_parser = parse_lines)]
    pub lines: usize,
    /// Only past entries since then: 30s or 5m ago, or a time from an earlier answer
    #[arg(long, value_name = "TIME", value_parser = parse_since)]
    pub since: Option<Since>,
    /// Only entries of this app
    #[arg(long, value_parser = parse_package)]
    pub package: Option<String>,
    /// Only entries of this level and above
    #[arg(
        long,
        value_enum,
        value_name = "LEVEL",
        ignore_case = true,
        default_value = "v"
    )]
    pub level: LogLevel,
    /// Go on with new entries until it is stopped or stdin closes
    #[arg(long)]
    pub follow: bool,
    /// Go on for this long, such as 20s
    #[arg(long = "for", value_name = "TIME", value_parser = parse_time)]
    pub time: Option<Duration>,
    #[command(flatten)]
    pub sdk: SdkOptions,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum LogLevel {
    V,
    D,
    I,
    W,
    E,
    F,
}

#[derive(Args)]
pub struct CreateArgs {
    /// A name for the AVD: letters, numbers, dots, underscores and hyphens
    #[arg(value_name = "NAME", value_parser = parse_avd_name)]
    pub name: String,
    /// The system image, as `images` lists it
    #[arg(long, value_name = "ID", value_parser = parse_image)]
    pub image: String,
    /// The device profile, as `profiles` lists it
    #[arg(long, value_name = "ID", value_parser = parse_profile)]
    pub profile: String,
    /// Internal storage, such as 12G
    #[arg(long, value_name = "SIZE", default_value = "10G", value_parser = parse_size)]
    pub storage: u32,
    /// If there is an AVD of this name, delete it with everything on it
    #[arg(long)]
    pub replace: bool,
    #[command(flatten)]
    pub sdk: SdkOptions,
}

/// For commands that need only the SDK's own tools.
#[derive(Args)]
pub struct ToolOptions {
    /// Use the programs in this Android SDK
    #[arg(long, value_name = "FOLDER")]
    pub sdk: Option<PathBuf>,
    /// Give up after this long, such as 30s or 10m
    #[arg(long, value_name = "TIME", value_parser = parse_time)]
    pub timeout: Option<Duration>,
}

#[derive(Args)]
pub struct StartArgs {
    /// The AVD's name
    #[arg(value_name = "NAME", value_parser = parse_text)]
    pub name: String,
    /// How Android begins. Default: cold
    #[arg(long, value_name = "MODE")]
    pub mode: Option<StartMode>,
    /// Without a window or sound. A lease's emulator never has them here
    #[arg(long)]
    pub headless: bool,
    /// If it runs already, use it as it is
    #[arg(long)]
    pub reuse: bool,
    /// Start the emulator of this lease of yours, if it is not running
    #[arg(long, value_name = "ID", value_parser = parse_lease, conflicts_with = "mode")]
    pub lease: Option<String>,
    /// Turn on Developer Options and USB debugging
    #[arg(long)]
    pub developer_options: bool,
    /// Give up if Android is not up after this long. Default: 3m
    #[arg(long, value_name = "TIME", value_parser = parse_time)]
    pub boot_timeout: Option<Duration>,
    #[command(flatten)]
    pub sdk: SdkOptions,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum StartMode {
    /// As after a power cut, with the data kept
    Cold,
    /// Where it last stopped, if the emulator saved that
    Quick,
    /// As new. This erases the AVD's data
    Wipe,
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("which").required(true).args(["name", "device"]))]
pub struct StopArgs {
    /// The AVD's name
    #[arg(value_name = "NAME", value_parser = parse_text)]
    pub name: Option<String>,
    /// The emulator's serial, instead of a name
    #[arg(long, value_name = "SERIAL", value_parser = parse_text)]
    pub device: Option<String>,
    #[command(flatten)]
    pub sdk: SdkOptions,
}

#[derive(Subcommand)]
pub enum Guard {
    /// Print the folder to put first on the PATH. Its adb runs the real one for leased devices
    Path,
    /// Show what adb means in this shell
    Status,
}

#[derive(Subcommand)]
pub enum Lease {
    /// Get a phone or an emulator for yourself. Starts the emulator if it is not running
    Acquire(Box<AcquireArgs>),
    /// Make sure that you still hold a lease and that its device answers
    Check {
        #[command(flatten)]
        id: LeaseId,
        /// Also make sure that this is its device
        #[arg(long, value_name = "SERIAL", alias = "serial", value_parser = parse_text)]
        device: Option<String>,
        /// Also make sure that it is for this AVD, or one of these
        #[arg(long, value_name = "NAME", value_parser = parse_text)]
        avd: Vec<String>,
        #[command(flatten)]
        sdk: SdkOptions,
    },
    /// Keep a lease for longer
    Renew {
        #[command(flatten)]
        id: LeaseId,
        /// How long from now, such as 30m or 2h
        #[arg(long, value_name = "TIME", default_value = "1h", value_parser = parse_long_time)]
        ttl: Duration,
        #[command(flatten)]
        sdk: SdkOptions,
    },
    /// Start a lease's emulator again, such as when Android on it hangs
    Restart {
        #[command(flatten)]
        id: LeaseId,
        #[command(flatten)]
        start: StartOptions,
        #[command(flatten)]
        sdk: SdkOptions,
    },
    /// End a lease. Its emulator keeps running for the next holder
    Release {
        #[command(flatten)]
        id: LeaseId,
        /// Stop the emulator too
        #[arg(long)]
        stop: bool,
        #[command(flatten)]
        sdk: SdkOptions,
    },
    /// Clear what ended leases left on an AVD. This can stop its emulator
    Recover {
        /// The AVD's name
        #[arg(long, value_name = "NAME", value_parser = parse_text)]
        avd: String,
        #[command(flatten)]
        sdk: SdkOptions,
    },
    /// Show every AVD and phone, and who has it
    Status {
        #[command(flatten)]
        adb: AdbOptions,
    },
    /// Show who has leased one device. Waits for nobody else and changes nothing
    Holder {
        /// The device's serial, as adb lists it
        #[arg(long, value_name = "SERIAL", alias = "serial", value_parser = parse_text)]
        device: String,
        #[command(flatten)]
        sdk: SdkOptions,
    },
    /// Keep everyone off a phone, and end its lease. For the phone's owner
    Hold {
        #[command(flatten)]
        phone: PhoneName,
        /// Tell others why
        #[arg(long, value_name = "TEXT", value_parser = parse_text)]
        note: Option<String>,
        #[command(flatten)]
        sdk: SdkOptions,
    },
    /// End a hold on a phone. For the phone's owner
    Unhold {
        #[command(flatten)]
        phone: PhoneName,
        #[command(flatten)]
        sdk: SdkOptions,
    },
    /// Pause new leases, or let them begin again. Holders can go on meanwhile
    Maintenance {
        state: Switch,
        #[command(flatten)]
        sdk: SdkOptions,
    },
}

#[derive(Args)]
pub struct LeaseId {
    /// The ID that acquire returned
    #[arg(long, value_name = "ID", value_parser = parse_lease)]
    pub lease: String,
}

#[derive(Args)]
pub struct PhoneName {
    /// The phone's hardware serial, or a serial that adb has for it
    #[arg(long, value_name = "SERIAL", value_parser = parse_text)]
    pub phone: String,
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("named").args(["avd", "phone"]))]
pub struct AcquireArgs {
    /// What you need it for. Others see this
    #[arg(long, value_name = "TEXT", value_parser = parse_text)]
    pub purpose: String,
    /// Lease this AVD instead of any that is free
    #[arg(long, value_name = "NAME", value_parser = parse_text, conflicts_with_all = ["api", "form", "playstore"])]
    pub avd: Option<String>,
    /// Lease this phone, by its hardware serial or a serial that adb has for it
    #[arg(long, value_name = "SERIAL", value_parser = parse_text, conflicts_with_all = [
        "api", "form", "playstore", "take_running", "port", "boot_timeout", "window", "audio",
    ])]
    pub phone: Option<String>,
    /// Only an AVD with this Android API level
    #[arg(long, value_name = "LEVEL", value_parser = clap::value_parser!(u32).range(1..))]
    pub api: Option<u32>,
    /// Only an AVD of this kind. Watches, TVs and cars are found only this way
    #[arg(long, value_name = "FORM")]
    pub form: Option<Form>,
    /// Only an AVD with the Play Store
    #[arg(long)]
    pub playstore: bool,
    /// Take over the AVD's emulator if it runs without a lease
    #[arg(long, requires = "avd")]
    pub take_running: bool,
    /// Take over from a lease that has expired, failed or been abandoned
    #[arg(long, requires = "named")]
    pub reclaim: bool,
    /// The emulator must use this port, an even number from 5554 to 5584
    #[arg(long, value_name = "PORT", value_parser = parse_port)]
    pub port: Option<u16>,
    /// How long the lease lasts, such as 30m or 2h
    #[arg(long, value_name = "TIME", default_value = "1h", value_parser = parse_long_time)]
    pub ttl: Duration,
    /// Wait this long for a device that is in use, such as 15m
    #[arg(long, value_name = "TIME", value_parser = parse_long_time)]
    pub wait: Option<Duration>,
    #[command(flatten)]
    pub start: StartOptions,
    /// Who you are. Default: ANDROPERATOR_LEASE_OWNER, or the agent session's ID
    #[arg(long, value_name = "NAME", value_parser = parse_text)]
    pub owner: Option<String>,
    /// The folder you work in. If it is deleted, others can take over the lease.
    /// Default: this Git worktree, or else the current folder
    #[arg(long, value_name = "FOLDER")]
    pub worktree: Option<PathBuf>,
    /// The computer you work on, if it is not this one
    #[arg(long, value_name = "NAME", value_parser = parse_text)]
    pub owner_host: Option<String>,
    #[command(flatten)]
    pub sdk: SdkOptions,
}

#[derive(Args)]
pub struct StartOptions {
    /// Give up if Android is not up after this long. Default: 3m
    #[arg(long, value_name = "TIME", value_parser = parse_time)]
    pub boot_timeout: Option<Duration>,
    /// Show the emulator's window
    #[arg(long)]
    pub window: bool,
    /// Let the emulator play sound
    #[arg(long)]
    pub audio: bool,
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Form {
    Phone,
    Fold,
    Tablet,
    Wear,
    Tv,
    Auto,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Switch {
    On,
    Off,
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
    parse_time_up_to(text, 1)
}

/// For leases, which last while people work.
fn parse_long_time(text: &str) -> Result<Duration, String> {
    parse_time_up_to(text, 7 * 24)
}

/// The limit is far beyond any use, and keeps clock arithmetic safe.
fn parse_time_up_to(text: &str, hours: u64) -> Result<Duration, String> {
    let expected = "expected a time above zero, such as 10s, 2m or 1h";
    let (number, unit) = text.split_at(text.len() - text.chars().last().map_or(0, char::len_utf8));
    let seconds = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        _ => return Err(expected.into()),
    };
    // Not a sign, which numbers may have in Rust.
    if !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(expected.into());
    }
    match number.parse::<u32>() {
        Ok(number @ 1..) if u64::from(number) * seconds <= hours * 3600 => {
            Ok(Duration::from_secs(u64::from(number) * seconds))
        }
        Ok(1..) => Err(format!("the longest time is {hours}h")),
        _ => Err(expected.into()),
    }
}

fn parse_recording_time(text: &str) -> Result<Duration, String> {
    let time = parse_time(text)?;
    if time > adbuddy_core::recording::LONGEST {
        return Err("the longest recording is 3m".into());
    }
    Ok(time)
}

fn parse_scale(text: &str) -> Result<u32, String> {
    match text.parse() {
        Ok(percent @ (100 | 75 | 50 | 25)) => Ok(percent),
        _ => Err("expected 100, 75, 50 or 25".into()),
    }
}

fn parse_switch(text: &str) -> Result<bool, String> {
    match text {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err("expected on or off".into()),
    }
}

fn parse_text(text: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err("it is blank".into());
    }
    Ok(text.into())
}

fn parse_transport_id(text: &str) -> Result<String, String> {
    match text.parse::<u64>() {
        Ok(id) => Ok(id.to_string()),
        Err(_) => Err("give the number that `adbuddy devices` has as transportId".into()),
    }
}

fn parse_package(text: &str) -> Result<String, String> {
    if !adbuddy_core::apps::is_package(text) {
        return Err("expected a package such as com.example.app".into());
    }
    Ok(text.into())
}

fn parse_lines(text: &str) -> Result<usize, String> {
    let lines = text.parse().ok().filter(|lines| *lines <= 50_000);
    lines.ok_or_else(|| "expected a number up to 50000".into())
}

fn parse_since(text: &str) -> Result<Since, String> {
    if let Some(micros) = adbuddy_core::time::parse(text) {
        return Ok(Since::Time(micros));
    }
    parse_long_time(text).map(Since::Ago).map_err(|_| {
        "expected a time such as 30s, 5m or 2h, or one such as 2026-12-24T06:03:00.123456Z".into()
    })
}

fn parse_link(text: &str) -> Result<String, String> {
    let link = adbuddy_core::apps::link(text);
    let expected = "expected a link such as https://example.com or myapp://page, without spaces";
    link.map(str::to_owned).ok_or_else(|| expected.into())
}

fn parse_avd_name(text: &str) -> Result<String, String> {
    if !adbuddy_core::avd_files::is_valid_name(text) {
        return Err(
            "use up to 80 letters, numbers, dots, underscores and hyphens, and begin \
                    with a letter or number"
                .into(),
        );
    }
    Ok(text.into())
}

fn parse_image(text: &str) -> Result<String, String> {
    if !adbuddy_core::catalog::is_image_id(text) {
        return Err(
            "expected an ID such as system-images;android-36;google_apis;arm64-v8a, in \
                    quotes"
                .into(),
        );
    }
    Ok(text.into())
}

fn parse_profile(text: &str) -> Result<String, String> {
    // `avdmanager` would take it for an option.
    if text.starts_with('-') {
        return Err("expected an ID such as pixel_9".into());
    }
    parse_text(text)
}

/// In gigabytes.
fn parse_size(text: &str) -> Result<u32, String> {
    let number = text.strip_suffix("GB").or(text.strip_suffix('G'));
    let number = number.filter(|it| it.bytes().all(|byte| byte.is_ascii_digit()));
    let size = number.and_then(|number| number.parse().ok());
    size.filter(|size| (1..=1024).contains(size))
        .ok_or_else(|| "expected a size from 1G to 1024G".into())
}

fn parse_lease(text: &str) -> Result<String, String> {
    let is_digit = |byte: u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    if text.len() != 8 || !text.bytes().all(is_digit) {
        return Err("a lease ID has 8 of the characters 0-9 and a-f".into());
    }
    Ok(text.into())
}

fn parse_port(text: &str) -> Result<u16, String> {
    let port = text.parse().ok();
    port.filter(|port| (5554..=5584).contains(port) && port % 2 == 0)
        .ok_or_else(|| "expected an even number from 5554 to 5584".into())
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

    /// Whatever is added here is also for `acts_only_on_the_connection_that_was_chosen`.
    #[test]
    fn every_command_with_a_device_can_name_its_connection() {
        fn look(command: &clap::Command, path: &str, found: &mut [Vec<String>; 2]) {
            let has = |id: &str| command.get_arguments().any(|arg| arg.get_id() == id);
            if has("device") {
                found[usize::from(has("transport_id"))].push(path.trim().to_owned());
            }
            for command in command.get_subcommands() {
                look(command, &format!("{path} {}", command.get_name()), found);
            }
        }
        let mut found = [vec![], vec![]];
        look(&Cli::command(), "", &mut found);
        let [without, with] = found;
        assert_eq!(without, ["emulator stop", "lease check", "lease holder"]);
        let expected = "screenshot|mirror|record|install|app current|app start|app stop|\
                        app restart|app clear|app uninstall|open-link|device show|\
                        device set dark-theme|device set navigation|device set layout-bounds|\
                        device set gpu-bars|device open-settings|logcat|head-unit status|\
                        head-unit open|head-unit start";
        assert_eq!(with.join("|"), expected);
    }

    #[test]
    fn reads_times() {
        assert_eq!(parse_time("10s"), Ok(Duration::from_secs(10)));
        for hour in ["60m", "1h"] {
            assert_eq!(parse_time(hour), Ok(Duration::from_secs(3600)));
        }
        let week = Duration::from_secs(7 * 24 * 3600);
        assert_eq!(parse_long_time("168h"), Ok(week));
        assert!(parse_long_time("169h").is_err());
        for text in [
            "",
            "s",
            "10",
            "0s",
            "-1s",
            "+1s",
            "2h",
            "1d",
            "1.5s",
            "61m",
            "5é",
            "99999999999s",
        ] {
            assert!(parse_time(text).is_err(), "{text}");
        }
    }
}
