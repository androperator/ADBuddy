@preconcurrency import Foundation

public typealias DeviceListResult = Result<[AndroidDevice], CommandLineToolError>
public typealias ScreenshotResult = Result<ScreenshotCaptureOutput, CommandLineToolError>
public typealias ScreenRecordingResult = Result<ScreenRecordingCaptureOutput, CommandLineToolError>

/// Where the app learns which devices are connected.
public protocol DeviceListing: Sendable {
    /// The complete list now and after every change. A failure means that there is no list for now.
    /// The stream ends when it cannot go on; ask for a new one to try again.
    func deviceUpdates(sdk: AndroidSDK) -> AsyncStream<DeviceListResult>
}

/// Where the app gets screenshots.
public protocol ScreenshotTaking: Sendable {
    /// Saves every image that the options ask for, or none, under new names in the folder.
    func screenshot(
        ofDevice device: AndroidDevice,
        sdk: AndroidSDK,
        in folder: URL,
        framing: ScreenshotFramingOptions,
        output: ScreenshotOutputOptions
    ) async -> ScreenshotResult
}

/// What a mirror or a recording may do with a device that somebody else may be using.
public enum DeviceAccess: Sendable {
    /// Refused if somebody else has the device.
    case control
    /// Shows or records the screen, and changes nothing.
    case viewOnly
    /// Only after the person at this Mac was asked.
    case controlDespiteLease
}

public typealias MirrorResult = Result<Void, CommandLineToolError>

public protocol DeviceMirroring: Sendable {
    /// Returns once the window is closed. Cancel the task to close it. `onStarted` gets the
    /// process that has the window.
    func mirror(
        device: AndroidDevice,
        sdk: AndroidSDK,
        access: DeviceAccess,
        onStarted: @escaping @MainActor @Sendable (Int32) -> Void
    ) async -> MirrorResult
}

public struct ScreenRecordingRequest: Sendable {
    public let device: AndroidDevice
    public let sdk: AndroidSDK
    public let folder: URL
    public let options: ScreenRecordingOptions
    public let framing: ScreenRecordingFramingOptions
    /// Matters only for Show taps, which changes a setting of the device.
    public var access: DeviceAccess

    public init(
        device: AndroidDevice,
        sdk: AndroidSDK,
        folder: URL,
        options: ScreenRecordingOptions,
        framing: ScreenRecordingFramingOptions,
        access: DeviceAccess = .control
    ) {
        self.device = device
        self.sdk = sdk
        self.folder = folder
        self.options = options
        self.framing = framing
        self.access = access
    }
}

public enum ScreenRecordingStage: Equatable, Sendable {
    case started
    /// Every clip has its final name. Only the frames are missing, and they are drawn even if this
    /// program quits. The warning is for whoever does not wait for them.
    case saved(warning: String?)
}

public protocol ScreenRecording: Sendable {
    /// Returns once everything is done. Cancel the task to stop recording; what was recorded is
    /// still saved, framed and returned.
    func record(
        _ request: ScreenRecordingRequest,
        onStage: @escaping @MainActor @Sendable (ScreenRecordingStage) -> Void
    ) async -> ScreenRecordingResult
}

public struct CommandLineToolError: LocalizedError, Equatable, Sendable {
    /// The command's own code, if it gave one.
    public let code: String?
    public let message: String
    /// Only if an emulator ended while it was being started.
    public let earlyEnd: EarlyEnd?
    /// It should work in a moment, without any help.
    public let isRetryable: Bool

    public struct EarlyEnd: Equatable, Sendable {
        /// Android had started, so somebody may have closed the window.
        public let wasUp: Bool
        /// It cannot be started again before its lease is cleared.
        public let needsClearing: Bool

        public init(wasUp: Bool, needsClearing: Bool) {
            self.wasUp = wasUp
            self.needsClearing = needsClearing
        }
    }

    public init(code: String? = nil, message: String, earlyEnd: EarlyEnd? = nil, isRetryable: Bool = false) {
        self.code = code
        self.message = message
        self.earlyEnd = earlyEnd
        self.isRetryable = isRetryable
    }

    public var errorDescription: String? { message }

    /// Somebody else has the device, or may have it.
    public var isAboutLease: Bool {
        guard let code else { return false }
        return code.hasPrefix("LEASE") || code.hasPrefix("PHONE_") || code == "ADB_QUERY_FAILED"
    }

    /// The command says only that not every record was cleared, whatever the reason.
    var ofClearing: Self {
        let reason: String? = switch code {
        case "LEASE_HELD": "Another task is using this emulator."
        case "LEASE_RESERVED": "Something is starting or changing this emulator."
        case "LEASE_NOT_GONE": "ADBuddy could not confirm that this emulator has stopped. If it has a window, close it. Then try again."
        case "LEASE_ENDPOINT_MISMATCH": "This emulator was started through another ADB server, so ADBuddy cannot check whether it is in use."
        case "ADB_QUERY_FAILED": "ADBuddy could not find out whether this emulator still runs. Try again in a minute."
        case "LEASE_CORRUPT_RECORD": "A lease record of this emulator is damaged, so ADBuddy cannot tell whether it is in use."
        case "LEASE_CONFLICTING_RECORDS": "This emulator has several lease records, so ADBuddy cannot tell whether it is in use."
        default: nil
        }
        guard let reason else { return self }
        // What follows says which files they are, or what ADB said.
        let keepsRest = ["ADB_QUERY_FAILED", "LEASE_CORRUPT_RECORD", "LEASE_CONFLICTING_RECORDS"].contains(code)
        let rest = keepsRest ? message.components(separatedBy: "\n\n").dropFirst() : []
        return .init(code: code, message: ([reason] + rest).joined(separator: "\n\n"))
    }

    static let missing = Self(message: "Part of ADBuddy is missing. Rebuild or reinstall ADBuddy.")
    /// The app was replaced by another version while it ran.
    static let otherVersion = Self(message: "ADBuddy was updated. Quit and reopen it.")
    static let unreadable = Self(message: "ADBuddy could not read its device list.")
    static let stopped = Self(message: "ADBuddy's device list stopped unexpectedly.")
    static let mirrorStopped = Self(message: "The mirror stopped unexpectedly.")
    static let recordingStopped = Self(message: "The recording stopped unexpectedly.")
    static let noSettings = Self(message: "ADBuddy could not read or save its capture settings.")
    static let noVirtualDevices = Self(message: "ADBuddy could not read its emulator list.")
    static let noCatalog = Self(message: "ADBuddy could not read what the Android SDK offers.")
    static let emulatorCommandStopped = Self(message: "ADBuddy stopped unexpectedly while it changed the emulator.")
    static let noHeadUnitStatus = Self(message: "ADBuddy could not check Android Auto.")
    static let headUnitDownloadStopped = Self(message: "The download stopped unexpectedly.")
    static let androidAutoNotOpened = Self(message: "ADBuddy could not open Android Auto on the device.")
    static let noDeviceDetails = Self(message: "ADBuddy could not read what the device is.")
    static let noForegroundApp = Self(message: "ADBuddy could not find out which app is in front.")
    static let deviceCommandStopped = Self(message: "ADBuddy stopped unexpectedly, so the device may or may not have done it.")
    static let noDroidSimProfiles = Self(message: "ADBuddy could not read the DroidSim profiles.")
    static let droidSimWindowLost = Self(message: "ADBuddy lost track of the app. Its window may still be open.")
    static let droidSimNotStopped = Self(message: "ADBuddy stopped unexpectedly, so the app may or may not be closed.")
    static let headUnitStopped = Self(message: "The Desktop Head Unit stopped unexpectedly.")
    static let logcatStopped = Self(message: "Logcat stopped unexpectedly.")
    static let noScreenshot = Self(message: "The screenshot stopped unexpectedly.")
}

/// The `adbuddy` command inside the app. See `docs/cli.md` in the repository for what it answers.
public struct CommandLineTool: DeviceListing, ScreenshotTaking, ScreenRecording, DeviceMirroring, CaptureSettingsKeeping,
    EmulatorControlling, EmulatorCreating, AndroidAutoRunning, DeviceControlling, DroidSimRunning, LogcatFollowing {
    private let executablePath: String
    private let runner = ProcessRunner()

    public init(executablePath: String = Self.bundledPath) {
        self.executablePath = executablePath
    }

    /// Beside whichever of the app's own programs is running.
    public static var bundledPath: String {
        let program = Bundle.main.executableURL ?? URL(fileURLWithPath: CommandLine.arguments[0])
        return program.resolvingSymlinksInPath()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Helpers/adbuddy").path
    }

    public func screenshot(
        ofDevice device: AndroidDevice,
        sdk: AndroidSDK,
        in folder: URL,
        framing: ScreenshotFramingOptions,
        output: ScreenshotOutputOptions
    ) async -> ScreenshotResult {
        guard FileManager.default.isExecutableFile(atPath: executablePath) else {
            return .failure(.missing)
        }
        // With `=`, a value that starts with a dash is still a value.
        var arguments = ["screenshot"] + Self.target(device, sdk) + ["--folder=\(folder.path)"]
        if framing.addsFrame { arguments.append("--frame") }
        if framing.alsoSavesOriginal { arguments.append("--original") }
        if framing.overlaysDeviceDetails { arguments.append("--label") }
        if output.alsoSavesFiftyPercentCopy { arguments.append("--half-size") }
        let result = await runner.run(executablePath: executablePath, arguments: arguments)
        return CommandLineReply(line: result.standardOutput)?.screenshot ?? .failure(.noScreenshot)
    }

    public func captureSettings() async -> CaptureSettingsResult {
        await settings([])
    }

    public func changeCaptureSettings(_ options: [String]) async -> CaptureSettingsResult {
        await settings(["set"] + options)
    }

    private func settings(_ arguments: [String]) async -> CaptureSettingsResult {
        guard FileManager.default.isExecutableFile(atPath: executablePath) else {
            return .failure(.missing)
        }
        let result = await runner.run(executablePath: executablePath, arguments: ["settings"] + arguments)
        return CommandLineReply(line: result.standardOutput)?.settings ?? .failure(.noSettings)
    }

    public func virtualDevices(measuresDisk: Bool) async -> VirtualDeviceListResult {
        await reply(to: ["avds"] + (measuresDisk ? ["--storage"] : []), orElse: .noVirtualDevices)
            .flatMap { $0.virtualDevices ?? .failure(.noVirtualDevices) }
    }

    public func startEmulator(
        _ name: String, mode: AndroidEmulatorStartMode, sdk: AndroidSDK, customized: AndroidSDK?
    ) async -> Result<String, CommandLineToolError> {
        var arguments = ["emulator", "start", "--sdk=\((customized ?? sdk).rootPath)"]
        if customized != nil { arguments.append("--adb=\(sdk.adbPath)") }
        let options: [String] = switch mode {
        // If it runs by now, that is as good.
        case .quickBoot: ["--mode=quick", "--reuse"]
        case .coldBoot: ["--mode=cold"]
        case .wipeData: ["--mode=wipe"]
        }
        return await reply(to: arguments + options + ["--", name], orElse: .emulatorCommandStopped)
            .flatMap { $0.startedEmulator ?? .failure(.emulatorCommandStopped) }
    }

    public func stopEmulator(_ name: String, sdk: AndroidSDK) async -> Result<Void, CommandLineToolError> {
        await changeEmulator(["emulator", "stop", "--sdk=\(sdk.rootPath)", "--", name])
    }

    public func deleteEmulator(_ name: String, sdk: AndroidSDK) async -> Result<Void, CommandLineToolError> {
        await changeEmulator(["emulator", "delete", "--sdk=\(sdk.rootPath)", "--", name])
    }

    public func clearLease(of name: String, sdk: AndroidSDK) async -> Result<Void, CommandLineToolError> {
        let result = await changeEmulator(["lease", "recover", "--sdk=\(sdk.rootPath)", "--avd=\(name)"])
        // Somebody else was faster.
        if case .failure(let error) = result, error.code == "LEASE_NOT_FOUND" { return .success(()) }
        return result.mapError(\.ofClearing)
    }

    public func hardwareProfiles(
        with tools: EmulatorToolchain
    ) async -> Result<[EmulatorHardwareProfile], CommandLineToolError> {
        await reply(to: ["emulator", "profiles", "--sdk=\(tools.sdk.rootPath)"], java: tools.javaHome, orElse: .noCatalog)
            .flatMap { $0.hardwareProfiles ?? .failure(.noCatalog) }
    }

    public func systemImages(
        includingDownloads: Bool, with tools: EmulatorToolchain
    ) async -> Result<[EmulatorSystemImage], CommandLineToolError> {
        let arguments = ["emulator", "images", "--sdk=\(tools.sdk.rootPath)"] + (includingDownloads ? [] : ["--installed"])
        return await reply(to: arguments, java: tools.javaHome, orElse: .noCatalog)
            .flatMap { $0.systemImages ?? .failure(.noCatalog) }
    }

    public func installSystemImageAcceptingLicenses(
        _ id: String, with tools: EmulatorToolchain
    ) async -> Result<Void, CommandLineToolError> {
        await changeEmulator(
            ["emulator", "install-image", "--sdk=\(tools.sdk.rootPath)", "--accept-licenses", "--", id], java: tools.javaHome
        )
    }

    public func createEmulator(
        _ request: EmulatorCreationRequest, with tools: EmulatorToolchain
    ) async -> Result<Void, CommandLineToolError> {
        await changeEmulator([
            "emulator", "create", "--sdk=\(tools.sdk.rootPath)", "--image=\(request.imageID)",
            "--profile=\(request.profileID)", "--storage=\(request.storageGB)G", "--", request.name,
        ], java: tools.javaHome)
    }

    public func headUnitStatus(
        device: AndroidDevice?, sdk: AndroidSDK
    ) async -> Result<HeadUnitStatus, CommandLineToolError> {
        let target = device.map { Self.target($0, sdk) } ?? ["--sdk=\(sdk.rootPath)"]
        return await reply(to: ["head-unit", "status"] + target, orElse: .noHeadUnitStatus)
            .flatMap { $0.headUnitStatus ?? .failure(.noHeadUnitStatus) }
    }

    public func installHeadUnitAcceptingLicenses(
        with tools: EmulatorToolchain
    ) async -> Result<Void, CommandLineToolError> {
        await reply(
            to: ["head-unit", "install", "--sdk=\(tools.sdk.rootPath)", "--accept-licenses"], java: tools.javaHome,
            orElse: .headUnitDownloadStopped
        ).flatMap(\.success)
    }

    public func open(
        _ page: AndroidAutoPage, on device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool
    ) async -> Result<Void, CommandLineToolError> {
        await reply(
            to: ["head-unit", "open", page.rawValue] + Self.target(device, sdk, despiteLease: despiteLease),
            orElse: .androidAutoNotOpened
        ).flatMap(\.success)
    }

    public func runHeadUnit(
        device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool, onStarted: @escaping @MainActor @Sendable () -> Void
    ) async -> Result<String?, CommandLineToolError> {
        guard !Task.isCancelled else { return .success(nil) }
        let arguments = ["head-unit", "start"] + Self.target(device, sdk, despiteLease: despiteLease)
        return await lastReply(to: arguments, orElse: .headUnitStopped) { reply in
            if reply.windowProcess != nil { onStarted() }
        }.flatMap { $0.headUnitWarning }
    }

    public func details(of device: AndroidDevice, sdk: AndroidSDK) async -> Result<AndroidDeviceDetails, CommandLineToolError> {
        await reply(to: ["device", "show"] + Self.target(device, sdk), orElse: .noDeviceDetails)
            .flatMap { $0.deviceDetails ?? .failure(.noDeviceDetails) }
    }

    public func foregroundApp(
        on device: AndroidDevice, sdk: AndroidSDK
    ) async -> Result<AndroidForegroundApplication, CommandLineToolError> {
        await reply(to: ["app", "current"] + Self.target(device, sdk), orElse: .noForegroundApp)
            .flatMap { $0.app ?? .failure(.noForegroundApp) }
    }

    public func perform(
        _ action: AndroidAppAction, on app: AndroidForegroundApplication, device: AndroidDevice, sdk: AndroidSDK,
        despiteLease: Bool
    ) async -> Result<AndroidForegroundApplication, CommandLineToolError> {
        let command: [String] = switch action {
        case .start: ["start"]
        case .forceStop: ["stop"]
        case .restart: ["restart"]
        case .clearData: ["clear"]
        case .clearDataAndRestart: ["clear", "--restart"]
        case .uninstall: ["uninstall"]
        }
        return await reply(
            to: ["app"] + command + Self.target(device, sdk, despiteLease: despiteLease) + ["--", app.packageID],
            orElse: .deviceCommandStopped
        ).flatMap { $0.app ?? .failure(.deviceCommandStopped) }
    }

    public func open(
        _ link: AndroidDeepLink, on device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool
    ) async -> Result<Void, CommandLineToolError> {
        let package = link.targetPackageID.map { ["--package=\($0)"] } ?? []
        return await reply(
            to: ["open-link"] + Self.target(device, sdk, despiteLease: despiteLease) + package + ["--", link.uri],
            orElse: .deviceCommandStopped
        ).flatMap(\.success)
    }

    public func change(
        _ setting: AndroidDeviceSettingAction, on device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool
    ) async -> Result<Void, CommandLineToolError> {
        let command: [String] = switch setting {
        case .openSystemSettings: ["open-settings"]
        case .toggleDarkTheme: ["set", "dark-theme", "toggle"]
        case .enableDarkTheme: ["set", "dark-theme", "on"]
        case .enableLightTheme: ["set", "dark-theme", "off"]
        case .enableGestureNavigation: ["set", "navigation", "gestures"]
        case .enableThreeButtonNavigation: ["set", "navigation", "buttons"]
        case .showLayoutBounds: ["set", "layout-bounds", "on"]
        case .hideLayoutBounds: ["set", "layout-bounds", "off"]
        case .showGPURenderingBars: ["set", "gpu-bars", "on"]
        case .hideGPURenderingBars: ["set", "gpu-bars", "off"]
        }
        return await reply(
            to: ["device"] + command + Self.target(device, sdk, despiteLease: despiteLease), orElse: .deviceCommandStopped
        ).flatMap(\.success)
    }

    public func install(
        _ archive: AndroidPackageArchive, on device: AndroidDevice, sdk: AndroidSDK, opensApp: Bool, despiteLease: Bool
    ) async -> Result<InstalledPackage, CommandLineToolError> {
        await reply(
            to: ["install"] + Self.target(device, sdk, despiteLease: despiteLease) + (opensApp ? ["--open"] : [])
                + ["--", archive.fileURL.path],
            orElse: .deviceCommandStopped
        ).flatMap { $0.installedPackage ?? .failure(.deviceCommandStopped) }
    }

    public func isDroidSimAvailable() async -> Bool {
        guard case let .success(reply) = await reply(to: ["capabilities"], orElse: .stopped) else { return false }
        return reply.isDroidSimAvailable
    }

    public func droidSimProfiles() async -> Result<[String], CommandLineToolError> {
        await reply(to: ["droidsim", "profiles"], orElse: .noDroidSimProfiles)
            .flatMap { $0.droidSimProfiles ?? .failure(.noDroidSimProfiles) }
    }

    public func openInDroidSim(
        _ archive: AndroidPackageArchive,
        profile: String,
        sdk: AndroidSDK?,
        onEvent: @escaping @MainActor @Sendable (DroidSimEvent) -> Void
    ) async -> Result<Void, CommandLineToolError> {
        let arguments = ["droidsim", "open", "--profile=\(profile)"] + (sdk.map { ["--sdk=\($0.rootPath)"] } ?? [])
        return await lastReply(to: arguments + ["--", archive.fileURL.path], orElse: .droidSimWindowLost) { reply in
            if let event = reply.droidSimEvent { onEvent(event) }
        }.flatMap(\.success)
    }

    public func stopDroidSim(instance: String) async -> Result<Void, CommandLineToolError> {
        await reply(to: ["droidsim", "stop", "--", instance], orElse: .droidSimNotStopped).flatMap(\.success)
    }

    public func followLogcat(
        of device: AndroidDevice,
        sdk: AndroidSDK,
        package: String?,
        onEvent: @escaping @MainActor @Sendable (LogcatEvent) -> Void
    ) async -> CommandLineToolError {
        let (failures, continuation) = AsyncStream.makeStream(of: CommandLineToolError.self)
        let arguments = ["logcat", "--follow", "--lines=5000"] + Self.target(device, sdk)
            + (package.map { ["--package=\($0)"] } ?? [])
        let end = follow(arguments) { line in
            let event: LogcatEvent
            var isLast = false
            if let line = try? JSONDecoder().decode(LogcatEntriesLine.self, from: line), line.protocolVersion == 1 {
                event = .entries(line.entries)
            } else if let reply = CommandLineReply(line: line) {
                isLast = reply.isLast
                if isLast, case let .failure(error) = reply.success { continuation.yield(error) }
                guard let other = reply.logcatEvent else { return isLast }
                event = other
            } else {
                // It could have the text of an entry, so it is not logged.
                AppLogger.devices.error("The adbuddy command printed a line that is not a reply")
                return false
            }
            DispatchQueue.main.sync { MainActor.assumeIsolated { onEvent(event) } }
            return isLast
        } onEnd: { failure in
            continuation.yield(failure.flatMap { $0 == .stopped ? nil : $0 } ?? .logcatStopped)
            continuation.finish()
        }
        return await withTaskCancellationHandler {
            // Only the first says why.
            for await failure in failures { return failure }
            return .logcatStopped
        } onCancel: {
            end()
        }
    }

    /// The only place that names a device. The command refuses if another one has its serial by now.
    private static func target(_ device: AndroidDevice, _ sdk: AndroidSDK, despiteLease: Bool = false) -> [String] {
        let connection = device.transportID.map { ["--transport-id=\($0)"] } ?? []
        return ["--sdk=\(sdk.rootPath)", "--device=\(device.serial)"] + connection
            + (despiteLease ? ["--ignore-lease"] : [])
    }

    private func changeEmulator(_ arguments: [String], java: String = "") async -> Result<Void, CommandLineToolError> {
        await reply(to: arguments, java: java, orElse: .emulatorCommandStopped).flatMap(\.success)
    }

    /// The only answer of a command that has just one.
    private func reply(
        to arguments: [String], java: String = "", orElse stopped: CommandLineToolError
    ) async -> Result<CommandLineReply, CommandLineToolError> {
        guard FileManager.default.isExecutableFile(atPath: executablePath) else {
            return .failure(.missing)
        }
        let environment = java.isEmpty ? nil
            : ProcessInfo.processInfo.environment.merging(["JAVA_HOME": java]) { $1 }
        let result = await runner.run(executablePath: executablePath, arguments: arguments, environment: environment)
        return CommandLineReply(line: result.standardOutput).map { .success($0) } ?? .failure(stopped)
    }

    public func deviceUpdates(sdk: AndroidSDK) -> AsyncStream<DeviceListResult> {
        AsyncStream { continuation in
            let end = follow(Self.arguments(sdk) + ["--watch"]) { reply in
                if let devices = reply.devices { continuation.yield(devices) }
            } onEnd: { failure in
                if let failure { continuation.yield(.failure(failure)) }
                continuation.finish()
            }
            continuation.onTermination = { _ in end() }
        }
    }

    public func mirror(
        device: AndroidDevice,
        sdk: AndroidSDK,
        access: DeviceAccess,
        onStarted: @escaping @MainActor @Sendable (Int32) -> Void
    ) async -> MirrorResult {
        guard !Task.isCancelled else { return .success(()) }
        var arguments = ["mirror"] + Self.target(device, sdk)
        switch access {
        case .control: break
        case .viewOnly: arguments.append("--view-only")
        case .controlDespiteLease: arguments.append("--ignore-lease")
        }
        return await lastReply(to: arguments, orElse: .mirrorStopped) { reply in
            if let pid = reply.windowProcess { onStarted(pid) }
        }.flatMap(\.success)
    }

    public func record(
        _ request: ScreenRecordingRequest,
        onStage: @escaping @MainActor @Sendable (ScreenRecordingStage) -> Void
    ) async -> ScreenRecordingResult {
        var arguments = ["record"] + Self.target(request.device, request.sdk) + [
            "--folder=\(request.folder.path)",
            "--bit-rate=\(request.options.bitRateMegabitsPerSecond)",
            "--scale=\(request.options.resolution.rawValue)",
        ]
        if request.framing.addsFrame {
            arguments.append("--frame")
            if request.framing.overlaysDeviceDetails { arguments.append("--label") }
        }
        if request.options.showsTaps, request.access != .viewOnly {
            arguments.append("--show-taps")
            if request.access == .controlDespiteLease {
                arguments.append("--ignore-lease")
            }
        }
        let last = await lastReply(to: arguments, orElse: .recordingStopped) { reply in
            if let stage = reply.recordingStage { onStage(stage) }
        }
        return last.flatMap { $0.recording ?? .failure(.recordingStopped) }.map { saved in
            // Without a last answer, this is what was safe before.
            guard request.framing.addsFrame, case let .success(reply) = last, !reply.isLast else { return saved }
            let warning = [saved.warning, "The device frame could not be finished."].compactMap(\.self)
            return .init(clips: saved.clips, warning: warning.joined(separator: " "))
        }
    }

    /// Runs a command until it ends. Canceling the task asks it to end, and still waits for that.
    ///
    /// If it dies after it said that a recording is safe, that is its last reply.
    private func lastReply(
        to arguments: [String],
        orElse stopped: CommandLineToolError,
        onEvent: @escaping @MainActor @Sendable (CommandLineReply) -> Void
    ) async -> Result<CommandLineReply, CommandLineToolError> {
        enum News {
            case event(CommandLineReply)
            case ended(Result<CommandLineReply, CommandLineToolError>)
        }
        let (news, continuation) = AsyncStream.makeStream(of: News.self)
        let end = follow(arguments) { reply in
            continuation.yield(reply.isLast ? .ended(.success(reply)) : .event(reply))
        } onEnd: { failure in
            if let failure {
                continuation.yield(.ended(.failure(failure == .stopped ? stopped : failure)))
            }
            continuation.finish()
        }
        return await withTaskCancellationHandler {
            // Not canceled itself, so that this returns only once the command has ended.
            await Task {
                var result = Result<CommandLineReply, CommandLineToolError>.failure(stopped)
                var saved: CommandLineReply?
                for await item in news {
                    switch item {
                    case let .event(reply):
                        if reply.recording != nil { saved = reply }
                        await onEvent(reply)
                    case let .ended(how): result = how
                    }
                }
                if case .failure(stopped) = result, let saved { return .success(saved) }
                return result
            }.value
        } onCancel: {
            end()
        }
    }

    /// Runs a command that prints a line for whatever happens. The returned function asks it to
    /// end, which it also does by itself when this app quits or crashes, because its input closes.
    /// `onEnd` comes last, with a failure if the command gave no last answer.
    private func follow(
        _ arguments: [String],
        onReply: @escaping @Sendable (CommandLineReply) -> Void,
        onEnd: @escaping @Sendable (CommandLineToolError?) -> Void
    ) -> @Sendable () -> Void {
        follow(arguments, onLine: { line in
            guard let reply = CommandLineReply(line: line) else {
                AppLogger.devices.error("The adbuddy command printed a line that is not a reply")
                return false
            }
            onReply(reply)
            return reply.isLast
        }, onEnd: onEnd)
    }

    /// The same, for whoever reads the lines in another way. `onLine` says whether it was the last.
    private func follow(
        _ arguments: [String],
        onLine: @escaping @Sendable (Data) -> Bool,
        onEnd: @escaping @Sendable (CommandLineToolError?) -> Void
    ) -> @Sendable () -> Void {
        guard FileManager.default.isExecutableFile(atPath: executablePath) else {
            onEnd(.missing)
            return {}
        }
        let process = Process()
        let input = Pipe()
        let output = Pipe()
        process.executableURL = URL(fileURLWithPath: executablePath)
        process.arguments = arguments
        process.standardInput = input
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
        } catch {
            onEnd(.init(message: error.localizedDescription))
            return {}
        }
        // It waits for as long as the command runs, so it must not take a shared thread.
        Thread.detachNewThread {
            var hasEnded = false
            Self.forEachLine(from: output.fileHandleForReading.fileDescriptor) { line in
                guard !hasEnded else { return }
                if onLine(line) {
                    hasEnded = true
                    try? input.fileHandleForWriting.close()
                }
            }
            try? output.fileHandleForReading.close()
            process.waitUntilExit()
            onEnd(hasEnded ? nil : .stopped)
        }
        return { try? input.fileHandleForWriting.close() }
    }

    private static func arguments(_ sdk: AndroidSDK) -> [String] {
        ["devices", "--sdk", sdk.rootPath]
    }

    /// Returns when nothing more can come.
    private static func forEachLine(from descriptor: Int32, _ use: (Data) -> Void) {
        var unread = Data()
        var buffer = [UInt8](repeating: 0, count: 65_536)
        while true {
            let count = read(descriptor, &buffer, buffer.count)
            if count < 0, errno == EINTR { continue }
            guard count > 0 else { return }
            unread.append(contentsOf: buffer[..<count])
            while let end = unread.firstIndex(of: UInt8(ascii: "\n")) {
                use(unread[..<end])
                unread = Data(unread[unread.index(after: end)...])
            }
        }
    }
}

/// One line from `adbuddy`.
struct CommandLineReply: Sendable {
    let isLast: Bool
    private let line: Data
    private let event: String?
    private let failure: CommandLineToolError?
    /// Where it failed.
    private let step: String?

    /// Nil if it is not a reply at all.
    init?(line: Data) {
        self.line = line
        let decoder = JSONDecoder()
        guard let version = try? decoder.decode(Version.self, from: line) else { return nil }
        guard version.protocolVersion == 1 else {
            failure = .otherVersion
            step = nil
            event = nil
            isLast = true
            return
        }
        guard let head = try? decoder.decode(Head.self, from: line) else { return nil }
        isLast = head.ok != nil
        event = head.event
        step = head.error?.details?.step
        failure = head.error.map { error in
            // It belongs to the app just as the command does.
            if ["MEDIA_HELPER_MISSING", "RECORDER_MISSING"].contains(error.code) {
                return .init(code: error.code, message: CommandLineToolError.missing.message)
            }
            let details = error.details
            // In these it is a file, which the message names.
            let isFile = ["OUTPUT_EXISTS", "OUTPUT_FAILED"].contains(error.code)
            let output = details?.adbOutput ?? details?.recorderOutput ?? details?.emulatorOutput
                ?? (isFile ? nil : details?.output) ?? details?.adbServer
            // The person can only remove the file that is in the way.
            let file = ["LEASE_CORRUPT_RECORD", "LEASE_CONFLICTING_RECORDS"].contains(error.code)
                ? details?.file ?? details?.files?.joined(separator: "\n") : nil
            let owner = error.details?.holder?.owner
            // An alert has no room for more.
            let more = output.map { String($0.suffix(4_000)) }
                ?? (owner?.label ?? owner?.worktree).flatMap(EmulatorLeaseHolder.singleLine).map { "In use by: \($0)" } ?? file ?? ""
            // An action of several steps can fail after one that matters.
            let done = details?.done ?? []
            let soFar = done.contains("clear") ? "Its data was cleared before that."
                : done.contains("stop") ? "It was stopped before that." : nil
            // The command's own hints are for those who type commands.
            let advice = switch (error.code, details?.step) {
            case ("DEVICE_REPLACED", _): "Choose the device again."
            case ("DROIDSIM_ALREADY_OPEN", _): "Stop the open window first, or choose another device profile."
            case ("DROIDSIM_NOT_SET_UP", _): "Set up DroidSim with ~/.android/bin/android-cli, then try again."
            case ("NO_FOREGROUND_APP", _): "Bring the app forward on the device and try again."
            case ("DEVICE_SETTING_FAILED", "read"), ("DEVICE_SETTING_FAILED", "verify"):
                "Try changing it in Android Settings."
            case ("DEVICE_SETTING_FAILED", "unsupported"): "Choose another navigation mode."
            default: ""
            }
            let parts = [Self.plain(error.message), details?.showTaps ?? details?.warning ?? soFar ?? "", advice, more]
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            let earlyEnd = error.code == "EMULATOR_START_FAILED" && details?.exited == true
                ? CommandLineToolError.EarlyEnd(wasUp: details?.wasUp == true, needsClearing: details?.recover == true)
                : nil
            return .init(
                code: error.code, message: parts.filter { !$0.isEmpty }.joined(separator: "\n\n"), earlyEnd: earlyEnd,
                isRetryable: details?.retryable == true
            )
        }
    }

    /// It can quote what another program wrote, such as a lease's purpose.
    private static func plain(_ message: String) -> String {
        let characters = message.unicodeScalars.map { scalar -> Character in
            switch scalar.properties.generalCategory {
            case .control where scalar != "\n", .format, .lineSeparator, .paragraphSeparator: " "
            default: Character(scalar)
            }
        }
        return String(characters.prefix(1_000))
    }

    /// Nil if the line is not about the device list.
    var devices: DeviceListResult? {
        if let failure { return .failure(failure) }
        if let body = try? JSONDecoder().decode(Body<DeviceList>.self, from: line) {
            return .success(body.data.devices.map(\.androidDevice))
        }
        return event == "devices" ? .failure(.unreadable) : nil
    }

    /// Nil if the line is not about AVDs.
    var virtualDevices: VirtualDeviceListResult? {
        if let failure { return .failure(failure) }
        guard let list = decoded(VirtualDeviceList.self) else { return nil }
        if let error = list.leaseError {
            AppLogger.emulator.debug("Could not read emulator leases: \(error.code, privacy: .public)")
        }
        return .success(list.avds.map(\.virtualDevice))
    }

    /// Nil if the line does not say which emulator was started.
    var startedEmulator: Result<String, CommandLineToolError>? {
        if let failure { return .failure(failure) }
        return decoded(StartedEmulator.self).map { .success($0.serial) }
    }

    /// Nil if the line is not about hardware profiles.
    var hardwareProfiles: Result<[EmulatorHardwareProfile], CommandLineToolError>? {
        if let failure { return .failure(failure) }
        return decoded(ProfileList.self).map { .success($0.profiles) }
    }

    /// Nil if the line is not about system images.
    var systemImages: Result<[EmulatorSystemImage], CommandLineToolError>? {
        if let failure { return .failure(failure) }
        return decoded(ImageList.self).map { .success($0.images) }
    }

    /// Nil if the line is not about the head unit.
    var headUnitStatus: Result<HeadUnitStatus, CommandLineToolError>? {
        if let failure { return .failure(failure) }
        return decoded(HeadUnitStatus.self).map { .success($0) }
    }

    /// What a head unit that ended left behind.
    var headUnitWarning: Result<String?, CommandLineToolError> {
        if let failure { return .failure(failure) }
        return .success(decoded(EndedHeadUnit.self)?.warning?.message)
    }

    /// Nil if the line is not about a device.
    var deviceDetails: Result<AndroidDeviceDetails, CommandLineToolError>? {
        if let failure { return .failure(failure) }
        return decoded(ShownDevice.self).map { .success($0.details) }
    }

    /// Nil if the line does not name an app.
    var app: Result<AndroidForegroundApplication, CommandLineToolError>? {
        if let failure { return .failure(failure) }
        return decoded(NamedApp.self).map { .success(.init(packageID: $0.package)) }
    }

    /// Nil if the line is not about an installation.
    var installedPackage: Result<InstalledPackage, CommandLineToolError>? {
        if let failure { return .failure(failure) }
        guard let installation = decoded(Installation.self) else { return nil }
        guard let open = installation.open else { return .success(.installed) }
        if open.opened == true { return .success(.opened) }
        let texts = [open.message.map(Self.plain), open.adbOutput.map { String($0.suffix(4_000)) }].compactMap(\.self)
        return .success(.notOpened(texts.isEmpty ? "Installed, but not opened." : texts.joined(separator: "\n\n")))
    }

    var isDroidSimAvailable: Bool {
        decoded(Capabilities.self)?.droidsim.available == true
    }

    /// Nil if the line is not about profiles.
    var droidSimProfiles: Result<[String], CommandLineToolError>? {
        if let failure { return .failure(failure) }
        return decoded(DroidSimProfiles.self).map { .success($0.profiles) }
    }

    /// Nil if the line is about something else.
    var droidSimEvent: DroidSimEvent? {
        switch event {
        case "started": decoded(DroidSimWindow.self).map { .opened(instance: $0.instance) }
        case "warning": failure.map { step == "adbd" ? .unlisted($0) : .leftover($0) }
        default: nil
        }
    }

    /// Nil if the line is about something else. Lines with entries are read in another way.
    var logcatEvent: LogcatEvent? {
        switch event {
        case "connected": .connected(isInstalled: decoded(LogcatConnection.self)?.packageInstalled)
        case "disconnected": .disconnected
        case "gap": .entries([LogcatEntry(gap: decoded(LogcatGap.self)?.message ?? LogcatGap.unknown)])
        default: nil
        }
    }

    /// Nil if the line is not about a screenshot.
    var screenshot: ScreenshotResult? {
        if let failure { return .failure(failure) }
        guard let saved = try? JSONDecoder().decode(Body<SavedScreenshot>.self, from: line).data else { return nil }
        return .success(ScreenshotCaptureOutput(
            primaryFileURL: URL(fileURLWithPath: saved.output),
            originalFileURL: saved.original.map { URL(fileURLWithPath: $0) },
            fiftyPercentFileURL: saved.halfSize.map { URL(fileURLWithPath: $0) }
        ))
    }

    /// Nil if the line is not about the capture settings.
    var settings: CaptureSettingsResult? {
        if let failure { return .failure(failure) }
        return decoded(CaptureSettings.self).map { .success($0) }
    }

    /// Nil if the line is about something else.
    var recordingStage: ScreenRecordingStage? {
        switch event {
        case "ready": .started
        case "stopped": .saved(warning: decoded(StoppedRecording.self).flatMap { Self.text(of: $0.warnings) })
        default: nil
        }
    }

    /// Nil if the line does not say what was recorded.
    var recording: ScreenRecordingResult? {
        if let failure { return .failure(failure) }
        if event == "stopped", let stopped = decoded(StoppedRecording.self), !stopped.clips.isEmpty {
            return .success(ScreenRecordingCaptureOutput(
                clips: stopped.clips.map { .init(primaryFileURL: URL(fileURLWithPath: $0), originalFileURL: nil) },
                warning: Self.text(of: stopped.warnings)
            ))
        }
        guard let saved = decoded(SavedRecording.self), !saved.clips.isEmpty else { return nil }
        return .success(ScreenRecordingCaptureOutput(
            clips: saved.clips.map { clip in
                ScreenRecordingClip(
                    primaryFileURL: URL(fileURLWithPath: clip.output),
                    originalFileURL: clip.original.map { URL(fileURLWithPath: $0) }
                )
            },
            warning: Self.text(of: saved.warnings)
        ))
    }

    private static func text(of warnings: [RecordingWarning]) -> String? {
        let texts = warnings.map { warning in
            let name = warning.file.map { path in
                // This one is still in a hidden folder.
                warning.code == "CLIP_NOT_MOVED" ? path : URL(fileURLWithPath: path).lastPathComponent
            }
            return name.map { "\($0): \(warning.message)" } ?? warning.message
        }
        return texts.isEmpty ? nil : texts.joined(separator: " ")
    }

    private func decoded<Content: Decodable>(_ content: Content.Type) -> Content? {
        try? JSONDecoder().decode(Body<Content>.self, from: line).data
    }

    /// The process that has a mirror's window. Nil if the line is about something else.
    var windowProcess: Int32? {
        guard event == "started" else { return nil }
        return try? JSONDecoder().decode(Body<Window>.self, from: line).data.pid
    }

    var success: Result<Void, CommandLineToolError> {
        failure.map { .failure($0) } ?? .success(())
    }

    private struct Version: Decodable { let protocolVersion: Int }

    private struct Head: Decodable {
        struct Failure: Decodable {
            struct Details: Decodable {
                struct Holder: Decodable {
                    struct Owner: Decodable {
                        let label: String?
                        let worktree: String?
                    }
                    let owner: Owner?
                }
                let adbOutput: String?
                let recorderOutput: String?
                let emulatorOutput: String?
                /// What a program of the Android SDK said.
                let output: String?
                let file: String?
                let files: [String]?
                /// Why the ADB server did not start.
                let adbServer: String?
                let retryable: Bool?
                let exited: Bool?
                let recover: Bool?
                let wasUp: Bool?
                /// The steps of an app action that worked.
                let done: [String]?
                let step: String?
                /// The setting may still be on.
                let showTaps: String?
                /// What a head unit left behind.
                let warning: String?
                let holder: Holder?
            }
            let code: String
            let message: String
            let details: Details?
        }
        let ok: Bool?
        let event: String?
        let error: Failure?
    }

    private struct Body<Content: Decodable>: Decodable { let data: Content }

    private struct DeviceList: Decodable { let devices: [ListedDevice] }

    private struct VirtualDeviceList: Decodable {
        struct Problem: Decodable { let code: String }
        let avds: [ListedVirtualDevice]
        let leaseError: Problem?
    }

    private struct StartedEmulator: Decodable { let serial: String }

    private struct ProfileList: Decodable { let profiles: [EmulatorHardwareProfile] }

    private struct ImageList: Decodable { let images: [EmulatorSystemImage] }

    private struct Capabilities: Decodable {
        struct Availability: Decodable { let available: Bool }
        let droidsim: Availability
    }

    private struct DroidSimProfiles: Decodable { let profiles: [String] }

    private struct DroidSimWindow: Decodable { let instance: String }

    private struct LogcatConnection: Decodable { let packageInstalled: Bool? }

    private struct LogcatGap: Decodable {
        static let unknown = "Entries may be missing here."
        let count: Int?
        let reason: String

        var message: String {
            switch reason {
            case "slowReader":
                "\(count.map { $0 == 1 ? "1 entry is" : "\($0.formatted()) entries are" } ?? "Entries are") missing here. This Mac was too busy."
            case "notInLog": "Entries may be missing here. The device no longer has them."
            case "clockChanged": "Entries may be missing here. The device's clock was set back."
            case "restarted": "Android was restarted. The end of its earlier log is missing."
            default: Self.unknown
            }
        }
    }

    private struct NamedApp: Decodable { let package: String }

    private struct Installation: Decodable {
        struct Opening: Decodable {
            /// Nil if nobody knows.
            let opened: Bool?
            let message: String?
            let adbOutput: String?
        }
        let file: String
        let open: Opening?
    }

    private struct Window: Decodable { let pid: Int32 }

    private struct EndedHeadUnit: Decodable {
        struct Warning: Decodable { let message: String }
        let warning: Warning?
    }

    private struct SavedRecording: Decodable {
        struct Clip: Decodable {
            let output: String
            let original: String?
        }
        let clips: [Clip]
        let warnings: [RecordingWarning]
    }

    private struct StoppedRecording: Decodable {
        let clips: [String]
        let warnings: [RecordingWarning]
    }

    private struct RecordingWarning: Decodable {
        let code: String
        let message: String
        let file: String?
    }

    private struct SavedScreenshot: Decodable {
        let output: String
        let original: String?
        let halfSize: String?
    }
}

private struct ListedDevice: Decodable {
    struct AVD: Decodable {
        let name: String
        let path: String
    }
    struct DroidSim: Decodable { let instance: String }

    private static let kinds: [String: AndroidDeviceKind] = ["emulator": .emulator, "droidsim": .droidSim]

    let serial: String
    let adbState: String
    let kind: String
    let name: String
    let model: String?
    let product: String?
    /// The code name.
    let device: String?
    let transportId: String?
    let avd: AVD?
    let droidsim: DroidSim?

    var androidDevice: AndroidDevice {
        AndroidDevice(
            serial: serial,
            displayName: name,
            connectionState: DeviceConnectionState(adbValue: adbState),
            kind: Self.kinds[kind] ?? .physical,
            model: model,
            product: product,
            deviceCodeName: device,
            transportID: transportId,
            avd: avd.map { RunningAVD(name: $0.name, path: $0.path) },
            droidSimInstance: droidsim?.instance
        )
    }
}

private struct ShownDevice: Decodable {
    struct Screen: Decodable {
        let width: Int
        let height: Int
        let density: Int
        let physicalWidth: Int
        let physicalHeight: Int
        let isOverridden: Bool
    }
    struct Display: Decodable {
        let id: String
        let width: Int
        let height: Int
        let density: Int
    }

    let androidVersion: String
    let apiLevel: Int
    let language: String?
    let screen: Screen?
    let internalDisplays: [Display]

    var details: AndroidDeviceDetails {
        AndroidDeviceDetails(
            androidVersion: androidVersion,
            apiLevel: String(apiLevel),
            screen: screen.flatMap { screen in
                AndroidDisplaySize(width: screen.physicalWidth, height: screen.physicalHeight).flatMap {
                    AndroidDeviceScreen(
                        physicalPixelSize: $0,
                        logicalPixelSize: AndroidDisplaySize(width: screen.width, height: screen.height),
                        logicalDensityDPI: screen.density,
                        usesDisplayOverride: screen.isOverridden
                    )
                }
            },
            languageIdentifier: language,
            displays: internalDisplays.compactMap { display in
                AndroidDisplaySize(width: display.width, height: display.height)
                    .flatMap { AndroidDeviceScreen(physicalPixelSize: $0, logicalDensityDPI: display.density) }
                    .map { AndroidDeviceDisplay(id: display.id, screen: $0) }
            }
        )
    }
}

private struct ListedVirtualDevice: Decodable {
    struct Screen: Decodable {
        let width: Int
        let height: Int
        let densityDpi: Int
    }

    let name: String
    let path: String
    let apiLevel: String?
    let screen: Screen?
    let lease: EmulatorLease?
    let diskBytes: UInt64?

    var virtualDevice: AndroidVirtualDevice {
        let version = apiLevel.flatMap { AndroidPlatformVersion.version(forAPILevel: $0) }
        let pixels = screen.flatMap { AndroidDisplaySize(width: $0.width, height: $0.height) }
        return AndroidVirtualDevice(
            name: name,
            deviceDetails: version.map { version in
                AndroidDeviceDetails(
                    androidVersion: version,
                    apiLevel: apiLevel ?? "",
                    screen: pixels.flatMap { .init(physicalPixelSize: $0, logicalDensityDPI: screen?.densityDpi ?? 0) }
                )
            },
            path: path, lease: lease, diskBytes: diskBytes
        )
    }
}

private enum AndroidPlatformVersion {
    private static let versionsByAPILevel: [Int: String] = [
        1: "1.0", 2: "1.1", 3: "1.5", 4: "1.6", 5: "2.0", 6: "2.0.1",
        7: "2.1", 8: "2.2", 9: "2.3", 10: "2.3.3", 11: "3.0", 12: "3.1",
        13: "3.2", 14: "4.0", 15: "4.0.3", 16: "4.1", 17: "4.2", 18: "4.3",
        19: "4.4", 20: "4.4W", 21: "5.0", 22: "5.1", 23: "6.0", 24: "7.0",
        25: "7.1", 26: "8.0", 27: "8.1", 28: "9", 29: "10", 30: "11",
        31: "12", 32: "12", 33: "13", 34: "14", 35: "15", 36: "16", 37: "17",
    ]

    /// Nil for a preview, which has a name instead of a number, such as `Baklava`.
    static func version(forAPILevel text: String) -> String? {
        text.split(separator: ".").first.flatMap { Int($0) }.flatMap { versionsByAPILevel[$0] }
    }
}
