/// Android apps in windows of their own, without an emulator. The windows stay when this app quits.
public protocol DroidSimRunning: Sendable {
    /// Whether this Mac has everything that DroidSim needs.
    func isDroidSimAvailable() async -> Bool

    /// What a window can look like, including the person's own profiles.
    func droidSimProfiles() async -> Result<[String], CommandLineToolError>

    /// Returns once the window is closed, or was never opened. Without an SDK, the app's data may not
    /// be found again under another file name.
    func openInDroidSim(
        _ archive: AndroidPackageArchive,
        profile: String,
        sdk: AndroidSDK?,
        onEvent: @escaping @MainActor @Sendable (DroidSimEvent) -> Void
    ) async -> Result<Void, CommandLineToolError>

    /// Closes a window, whoever opened it. It is no failure if there is none.
    func stopDroidSim(instance: String) async -> Result<Void, CommandLineToolError>
}

public enum DroidSimEvent: Equatable, Sendable {
    /// DroidSim runs. The app can still fail to start.
    case opened(instance: String)
    /// The window works, but it is not among the connected devices.
    case unlisted(CommandLineToolError)
    /// The window has closed, but it may still be among the connected devices.
    case leftover(CommandLineToolError)
}
