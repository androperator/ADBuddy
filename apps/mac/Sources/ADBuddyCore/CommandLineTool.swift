@preconcurrency import Foundation

public typealias DeviceListResult = Result<[AndroidDevice], CommandLineToolError>
public typealias ScreenshotResult = Result<ScreenshotCaptureOutput, CommandLineToolError>
public typealias ScreenRecordingResult = Result<ScreenRecordingCaptureOutput, CommandLineToolError>

/// Where the app learns which devices are connected.
public protocol DeviceListing: Sendable {
    func devices(sdk: AndroidSDK) async -> DeviceListResult
    /// The complete list now and after every change. A failure means that there is no list for now.
    /// The stream ends when it cannot go on; ask for a new one to try again.
    func deviceUpdates(sdk: AndroidSDK) -> AsyncStream<DeviceListResult>
}

/// Where the app gets screenshots.
public protocol ScreenshotTaking: Sendable {
    /// Saves every image that the options ask for, or none, under new names in the folder.
    func screenshot(
        ofDevice serial: String,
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
        device serial: String,
        sdk: AndroidSDK,
        access: DeviceAccess,
        onStarted: @escaping @MainActor @Sendable (Int32) -> Void
    ) async -> MirrorResult
}

public struct ScreenRecordingRequest: Sendable {
    public let serial: String
    public let sdk: AndroidSDK
    public let folder: URL
    public let options: ScreenRecordingOptions
    public let framing: ScreenRecordingFramingOptions
    /// Matters only for Show taps, which changes a setting of the device.
    public var access: DeviceAccess

    public init(
        serial: String,
        sdk: AndroidSDK,
        folder: URL,
        options: ScreenRecordingOptions,
        framing: ScreenRecordingFramingOptions,
        access: DeviceAccess = .control
    ) {
        self.serial = serial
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

    public init(code: String? = nil, message: String) {
        self.code = code
        self.message = message
    }

    public var errorDescription: String? { message }

    /// Somebody else has the device, or may have it.
    public var isAboutLease: Bool {
        guard let code else { return false }
        return code.hasPrefix("LEASE") || code.hasPrefix("PHONE_") || code == "ADB_QUERY_FAILED"
    }

    static let missing = Self(message: "Part of ADBuddy is missing. Rebuild or reinstall ADBuddy.")
    /// The app was replaced by another version while it ran.
    static let otherVersion = Self(message: "ADBuddy was updated. Quit and reopen it.")
    static let unreadable = Self(message: "ADBuddy could not read its device list.")
    static let stopped = Self(message: "ADBuddy's device list stopped unexpectedly.")
    static let mirrorStopped = Self(message: "The mirror stopped unexpectedly.")
    static let recordingStopped = Self(message: "The recording stopped unexpectedly.")
    static let noSettings = Self(message: "ADBuddy could not read or save its capture settings.")
    static let noScreenshot = Self(message: "The screenshot stopped unexpectedly.")
}

/// The `adbuddy` command inside the app. See `docs/cli.md` in the repository for what it answers.
public struct CommandLineTool: DeviceListing, ScreenshotTaking, ScreenRecording, DeviceMirroring, CaptureSettingsKeeping {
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

    public func devices(sdk: AndroidSDK) async -> DeviceListResult {
        guard FileManager.default.isExecutableFile(atPath: executablePath) else {
            return .failure(.missing)
        }
        let result = await runner.run(executablePath: executablePath, arguments: Self.arguments(sdk))
        return CommandLineReply(line: result.standardOutput)?.devices ?? .failure(.stopped)
    }

    public func screenshot(
        ofDevice serial: String,
        sdk: AndroidSDK,
        in folder: URL,
        framing: ScreenshotFramingOptions,
        output: ScreenshotOutputOptions
    ) async -> ScreenshotResult {
        guard FileManager.default.isExecutableFile(atPath: executablePath) else {
            return .failure(.missing)
        }
        // With `=`, a value that starts with a dash is still a value.
        var arguments = ["screenshot", "--sdk=\(sdk.rootPath)", "--device=\(serial)", "--folder=\(folder.path)"]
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
        device serial: String,
        sdk: AndroidSDK,
        access: DeviceAccess,
        onStarted: @escaping @MainActor @Sendable (Int32) -> Void
    ) async -> MirrorResult {
        guard !Task.isCancelled else { return .success(()) }
        var arguments = ["mirror", "--sdk=\(sdk.rootPath)", "--device=\(serial)"]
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
        var arguments = [
            "record", "--sdk=\(request.sdk.rootPath)", "--device=\(request.serial)",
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
                guard let reply = CommandLineReply(line: line) else {
                    AppLogger.devices.error("The adbuddy command printed a line that is not a reply")
                    return
                }
                onReply(reply)
                if reply.isLast {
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

    /// Nil if it is not a reply at all.
    init?(line: Data) {
        self.line = line
        let decoder = JSONDecoder()
        guard let version = try? decoder.decode(Version.self, from: line) else { return nil }
        guard version.protocolVersion == 1 else {
            failure = .otherVersion
            event = nil
            isLast = true
            return
        }
        guard let head = try? decoder.decode(Head.self, from: line) else { return nil }
        isLast = head.ok != nil
        event = head.event
        failure = head.error.map { error in
            // It belongs to the app just as the command does.
            if ["MEDIA_HELPER_MISSING", "RECORDER_MISSING"].contains(error.code) {
                return .init(code: error.code, message: CommandLineToolError.missing.message)
            }
            let output = error.details?.adbOutput ?? error.details?.recorderOutput
            let owner = error.details?.holder?.owner
            // An alert has no room for more.
            let more = output.map { String($0.suffix(4_000)) }
                ?? (owner?.label ?? owner?.worktree).map { "In use by: \($0)" } ?? ""
            let parts = [error.message, error.details?.showTaps ?? "", more]
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            return .init(code: error.code, message: parts.filter { !$0.isEmpty }.joined(separator: "\n\n"))
        }
    }

    /// Nil if the line is not about the device list.
    var devices: DeviceListResult? {
        if let failure { return .failure(failure) }
        if let body = try? JSONDecoder().decode(Body<DeviceList>.self, from: line) {
            return .success(body.data.devices.map(\.androidDevice))
        }
        return event == "devices" ? .failure(.unreadable) : nil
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
                /// The setting may still be on.
                let showTaps: String?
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

    private struct Window: Decodable { let pid: Int32 }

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
