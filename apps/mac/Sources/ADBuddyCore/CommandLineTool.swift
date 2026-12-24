@preconcurrency import Foundation

public typealias DeviceListResult = Result<[AndroidDevice], CommandLineToolError>
public typealias ScreenshotResult = Result<ScreenshotCaptureOutput, CommandLineToolError>

/// Where the app and the MCP server learn which devices are connected.
public protocol DeviceListing: Sendable {
    func devices(sdk: AndroidSDK) async -> DeviceListResult
    /// The complete list now and after every change. A failure means that there is no list for now.
    /// The stream ends when it cannot go on; ask for a new one to try again.
    func deviceUpdates(sdk: AndroidSDK) -> AsyncStream<DeviceListResult>
}

/// Where the app and the MCP server get screenshots.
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

public struct CommandLineToolError: Error, Equatable, Sendable {
    /// The command's own code, if it gave one.
    public let code: String?
    public let message: String

    public init(code: String? = nil, message: String) {
        self.code = code
        self.message = message
    }

    static let missing = Self(message: "Part of ADBuddy is missing. Rebuild or reinstall ADBuddy.")
    /// The app was replaced by another version while it ran.
    static let otherVersion = Self(message: "ADBuddy was updated. Quit and reopen it.")
    static let unreadable = Self(message: "ADBuddy could not read its device list.")
    static let stopped = Self(message: "ADBuddy's device list stopped unexpectedly.")
    static let noScreenshot = Self(message: "The screenshot stopped unexpectedly.")
}

/// The `adbuddy` command inside the app. See `docs/cli.md` in the repository for what it answers.
public struct CommandLineTool: DeviceListing, ScreenshotTaking {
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

    public func deviceUpdates(sdk: AndroidSDK) -> AsyncStream<DeviceListResult> {
        AsyncStream { continuation in
            guard FileManager.default.isExecutableFile(atPath: executablePath) else {
                continuation.yield(.failure(.missing))
                continuation.finish()
                return
            }
            let process = Process()
            let input = Pipe()
            let output = Pipe()
            process.executableURL = URL(fileURLWithPath: executablePath)
            process.arguments = Self.arguments(sdk) + ["--watch"]
            process.standardInput = input
            process.standardOutput = output
            process.standardError = FileHandle.nullDevice
            // It ends by itself when its input closes, also if this app quits or crashes.
            continuation.onTermination = { _ in try? input.fileHandleForWriting.close() }
            do {
                try process.run()
            } catch {
                continuation.yield(.failure(.init(message: error.localizedDescription)))
                continuation.finish()
                return
            }
            // It waits for as long as the app runs, so it must not take a shared thread.
            Thread.detachNewThread {
                var hasEnded = false
                Self.forEachLine(from: output.fileHandleForReading.fileDescriptor) { line in
                    guard !hasEnded else { return }
                    guard let reply = CommandLineReply(line: line) else {
                        AppLogger.devices.error("The device list had a line that is not a reply")
                        return
                    }
                    if let devices = reply.devices {
                        continuation.yield(devices)
                    }
                    if reply.isLast {
                        hasEnded = true
                        try? input.fileHandleForWriting.close()
                    }
                }
                try? output.fileHandleForReading.close()
                process.waitUntilExit()
                if !hasEnded {
                    continuation.yield(.failure(.stopped))
                }
                continuation.finish()
            }
        }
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
struct CommandLineReply {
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
            if error.code == "MEDIA_HELPER_MISSING" {
                return .init(code: error.code, message: CommandLineToolError.missing.message)
            }
            let adbOutput = error.details?.adbOutput?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let message = adbOutput.isEmpty ? error.message : "\(error.message)\n\n\(adbOutput)"
            return .init(code: error.code, message: message)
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

    private struct Version: Decodable { let protocolVersion: Int }

    private struct Head: Decodable {
        struct Failure: Decodable {
            struct Details: Decodable { let adbOutput: String? }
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
