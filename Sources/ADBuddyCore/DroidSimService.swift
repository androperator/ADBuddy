import Darwin
import Foundation

public enum DroidSimFailure: Equatable, Sendable {
    case unavailable
    case alreadyOpen
    case openFailed(String)
    case notListed(String)
    case stopFailed(String)

    public var title: String {
        switch self {
        case .unavailable:
            "DroidSim Is Not Available"
        case .openFailed:
            "Could Not Open App in DroidSim"
        case .alreadyOpen:
            "App Is Already Open in DroidSim"
        case .notListed:
            "DroidSim App Is Not Listed"
        case .stopFailed:
            "Could Not Stop DroidSim App"
        }
    }

    public var detail: String {
        switch self {
        case .unavailable:
            "Set up DroidSim with ~/.android/bin/android-cli, then try again."
        case .alreadyOpen:
            "Stop the open window first, or choose another device profile."
        case .openFailed(let message), .notListed(let message), .stopFailed(let message):
            message
        }
    }
}

public enum DroidSimResult: Equatable, Sendable {
    case success
    case failure(DroidSimFailure)
}

/// Opens single-app DroidSim windows and the ADB endpoint that lists each one.
public struct DroidSimService: Sendable {
    public static let environment = ["ANDROID_CLI_APKSIM": "1"]
    public static let defaultProfile = "phone"
    /// `ctl` exits with this status when no app is running in the instance.
    private static let notRunningStatus: Int32 = 3

    private let commandLinePath: String
    private let processRunner: any ProcessRunning
    private let applicationLauncher: any ApplicationProcessLaunching
    private let nextPort: @Sendable () -> Int?
    private let terminate: @Sendable (Int32) -> Bool

    public init(
        commandLinePath: String,
        processRunner: any ProcessRunning = EnvironmentProcessRunner(adding: DroidSimService.environment),
        applicationLauncher: any ApplicationProcessLaunching = ApplicationProcessLauncher(),
        nextPort: @escaping @Sendable () -> Int? = { DroidSimPort.next() },
        terminate: @escaping @Sendable (Int32) -> Bool = {
            // A process that already exited needs no stopping.
            kill($0, SIGTERM) == 0 || errno == ESRCH
        }
    ) {
        self.commandLinePath = commandLinePath
        self.processRunner = processRunner
        self.applicationLauncher = applicationLauncher
        self.nextPort = nextPort
        self.terminate = terminate
    }

    /// Includes the user's own profiles. Falls back to the default profile.
    public func profiles() async -> [String] {
        let result = await run(["profiles", "--names"])
        let names = result.succeeded
            ? String(decoding: result.standardOutput, as: UTF8.self)
                .split(whereSeparator: \.isNewline)
                .map { $0.trimmingCharacters(in: .whitespaces) }
                .filter { !$0.isEmpty }
            : []
        return names.isEmpty ? [Self.defaultProfile] : names
    }

    /// Names the app's sandbox after its package so its data survives reopening.
    public func instanceName(
        for archive: AndroidPackageArchive,
        profile: String,
        aapt2Path: String?
    ) async -> String {
        var packageID: String?
        if let aapt2Path {
            let result = await processRunner.run(
                executablePath: aapt2Path,
                arguments: ["dump", "badging", archive.fileURL.path]
            )
            if result.succeeded {
                packageID = AndroidAPKLaunchTargetParser.packageID(
                    in: String(decoding: result.standardOutput, as: UTF8.self)
                )
            }
        }
        return DroidSimInstanceName.make(
            app: packageID ?? archive.fileURL.deletingPathExtension().lastPathComponent,
            profile: profile
        )
    }

    /// `onAppExit` receives nil when the app closed normally.
    public func open(
        _ archive: AndroidPackageArchive,
        profile: String,
        instance: String,
        onAppExit: @escaping @Sendable (DroidSimFailure?) -> Void,
        onEndpointFailure: @escaping @Sendable (DroidSimFailure) -> Void
    ) async -> DroidSimResult {
        // DroidSim would start a second engine on the same data.
        guard await !run(["ctl", instance, "ping"]).succeeded else {
            return .failure(.alreadyOpen)
        }
        // An endpoint can outlive its app, and a second one gets its own serial.
        _ = await stopEndpoint(of: instance)

        do {
            try launch([archive.fileURL.path, "--profile", profile, "--instance", instance, "--window"]) { status, output in
                onAppExit(Self.appFailure(exitStatus: status, standardError: output))
            }
        } catch {
            AppLogger.droidSim.error("Could not start DroidSim: \(error.localizedDescription, privacy: .public)")
            return .failure(.openFailed(error.localizedDescription))
        }

        do {
            // Without a port, DroidSim takes the first free one, where emulators start.
            let port = nextPort().map { ["--port", String($0)] } ?? []
            try launch(["adbd", "--instance", instance] + port) { status, output in
                guard status != 0 else { return }
                onEndpointFailure(.notListed(
                    Self.message(in: output) ?? "Its ADB connection exited with status \(status)."
                ))
            }
        } catch {
            AppLogger.droidSim.error("Could not start DroidSim ADB: \(error.localizedDescription, privacy: .public)")
            return .failure(.notListed(error.localizedDescription))
        }

        AppLogger.droidSim.info("Requested DroidSim app window")
        return .success
    }

    public func stop(instance: String) async -> DroidSimResult {
        let result = await run(["ctl", instance, "quit"])
        guard result.succeeded || result.exitStatus == Self.notRunningStatus else {
            let message = Self.failureMessage(from: result)
            AppLogger.droidSim.error("Could not stop DroidSim app: \(message, privacy: .public)")
            return .failure(.stopFailed(message))
        }

        // The device stays listed until its endpoint process stops too.
        guard await stopEndpoint(of: instance) else {
            AppLogger.droidSim.error("Could not stop DroidSim ADB endpoint")
            return .failure(.stopFailed("The app closed, but its ADB connection could not be stopped."))
        }
        AppLogger.droidSim.info("Stopped DroidSim app")
        return .success
    }

    /// Returns false if the process list or an endpoint could not be handled.
    @discardableResult
    public func stopEndpoint(of instance: String) async -> Bool {
        let result = await processRunner.run(
            executablePath: "/bin/ps",
            arguments: ["-axo", "pid=,command="]
        )
        guard result.succeeded else {
            return false
        }
        // Endpoints may predate this ADBuddy launch, so find them by instance.
        let processIdentifiers = DroidSimEndpointProcessParser.processIdentifiers(
            for: instance,
            in: String(decoding: result.standardOutput, as: UTF8.self)
        )
        return processIdentifiers.map(terminate).allSatisfy { $0 }
    }

    /// The app's live display. ADB reports a phone for every profile.
    func screen(of instance: String) async -> AndroidDeviceScreen? {
        let result = await run(["ctl", instance, "display"])
        guard result.succeeded,
              let display = try? JSONDecoder().decode(DroidSimDisplay.self, from: result.standardOutput),
              let size = AndroidDisplaySize(width: display.width, height: display.height) else {
            return nil
        }
        return AndroidDeviceScreen(physicalPixelSize: size, logicalDensityDPI: display.densityDpi)
    }

    func captureScreenshot(of instance: String) async -> ProcessResult {
        await run(["screenshot", "--instance", instance, "-"])
    }

    private func run(_ arguments: [String]) async -> ProcessResult {
        await processRunner.run(executablePath: commandLinePath, arguments: ["apksim", "--"] + arguments)
    }

    private func launch(_ arguments: [String], onExit: @escaping ApplicationProcessExitHandler) throws {
        try applicationLauncher.launch(
            executablePath: commandLinePath,
            arguments: ["apksim", "--"] + arguments,
            environment: ProcessInfo.processInfo.environment.merging(Self.environment) { _, added in added },
            onExit: onExit
        )
    }

    static func appFailure(exitStatus: Int32, standardError: String) -> DroidSimFailure? {
        switch exitStatus {
        case 0:
            nil
        case 1:
            .openFailed("The app crashed.")
        case 3:
            .openFailed("The app stopped responding.")
        default:
            .openFailed(message(in: standardError) ?? "DroidSim exited with status \(exitStatus).")
        }
    }

    /// DroidSim prefixes its own errors, which separates them from app logs.
    private static func message(in output: String) -> String? {
        for line in output.split(whereSeparator: \.isNewline) {
            for prefix in ["droidsim: ", "droidsim adbd: ", "droidsim ctl: "] where line.hasPrefix(prefix) {
                return String(line.dropFirst(prefix.count))
            }
        }
        return nil
    }

    static func failureMessage(from result: ProcessResult) -> String {
        if result.exitStatus == notRunningStatus {
            return "No app is running in this DroidSim window."
        }
        if let failureDescription = result.failureDescription, !failureDescription.isEmpty {
            return "Could not start DroidSim: \(failureDescription)"
        }
        let standardError = String(decoding: result.standardError, as: UTF8.self)
        if let message = message(in: standardError) {
            return message
        }
        return "DroidSim exited with status \(result.exitStatus ?? -1)."
    }
}

private struct DroidSimDisplay: Decodable {
    let width: Int
    let height: Int
    let densityDpi: Int
}

enum DroidSimInstanceName {
    private static let prefix = "adbuddy-"
    private static let maximumLength = 64
    private static let allowedCharacters = Set(
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789._-"
    )

    /// The prefix keeps ADBuddy's app data apart from instances made elsewhere.
    static func make(app: String, profile: String) -> String {
        let suffix = "-" + sanitized(profile).prefix(20)
        let availableLength = maximumLength - prefix.count - suffix.count
        return prefix + sanitized(app).suffix(availableLength) + suffix
    }

    static func displayName(for instance: String) -> String {
        instance.hasPrefix(prefix) ? String(instance.dropFirst(prefix.count)) : instance
    }

    private static func sanitized(_ value: String) -> String {
        String(value.map { allowedCharacters.contains($0) ? $0 : "-" })
    }
}

enum DroidSimEndpointProcessParser {
    /// Matches `.../apksim adbd ... --instance NAME`, not its android-cli parent,
    /// which exits by itself once the endpoint stops.
    static func processIdentifiers(for instance: String, in output: String) -> [Int32] {
        output.split(whereSeparator: \.isNewline).compactMap { line in
            let fields = line.split(whereSeparator: \.isWhitespace)
            guard let processIdentifier = fields.first.flatMap({ Int32($0) }),
                  let command = fields.indices.dropFirst(2).first(where: {
                      fields[$0] == "adbd" && fields[$0 - 1].hasSuffix("/apksim")
                  }),
                  let option = fields[command...].firstIndex(of: "--instance"),
                  fields.indices.contains(option + 1),
                  fields[option + 1] == instance else {
                return nil
            }
            return processIdentifier
        }
    }
}
