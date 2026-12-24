import Foundation

public enum AndroidEmulatorVirtualDeviceListResult: Equatable, Sendable {
    case success([AndroidVirtualDevice])
    case failure(AndroidEmulatorFailure)
}

public enum AndroidEmulatorLaunchResult: Equatable, Sendable {
    case launched
    case failure(AndroidEmulatorFailure)
}

public enum AndroidEmulatorStopResult: Equatable, Sendable {
    case stopped
    case failure(AndroidEmulatorFailure)
}

public enum AndroidEmulatorStartMode: Equatable, Sendable {
    case quickBoot
    case coldBoot
    case wipeData

    public var displayName: String {
        switch self {
        case .quickBoot:
            "Start"
        case .coldBoot:
            "Cold Boot"
        case .wipeData:
            "Wipe Data and Start"
        }
    }
}

public enum AndroidEmulatorFailure: Equatable, Sendable {
    case sdkUnavailable(AndroidSDKFailure)
    case emulatorNotFound
    case commandFailed(String)
    case launchFailed(String)
    case blocked(String)

    public var title: String {
        switch self {
        case .sdkUnavailable(let failure):
            failure.title
        case .emulatorNotFound:
            "Android Emulator Not Found"
        case .commandFailed:
            "Could Not List Android Emulators"
        case .launchFailed:
            "Could Not Open Android Emulator"
        case .blocked:
            "Emulator Is Not Available"
        }
    }

    public var detail: String {
        switch self {
        case .sdkUnavailable(let failure):
            failure.detail
        case .emulatorNotFound:
            "Install the Android Emulator package in the Android SDK."
        case .commandFailed(let message), .launchFailed(let message), .blocked(let message):
            message
        }
    }
}

public struct AndroidEmulatorService: Sendable {
    private let emulatorPath: String
    private let adbPath: String
    private let processRunner: any ProcessRunning
    private let applicationLauncher: any ApplicationProcessLaunching
    private let isExecutable: @Sendable (String) -> Bool

    public init(
        sdk: AndroidSDK,
        processRunner: any ProcessRunning,
        applicationLauncher: any ApplicationProcessLaunching = ApplicationProcessLauncher(),
        isExecutable: @escaping @Sendable (String) -> Bool = {
            FileManager.default.isExecutableFile(atPath: $0)
        }
    ) {
        emulatorPath = URL(fileURLWithPath: sdk.rootPath)
            .appendingPathComponent("emulator", isDirectory: true)
            .appendingPathComponent("emulator")
            .path
        adbPath = sdk.adbPath
        self.processRunner = processRunner
        self.applicationLauncher = applicationLauncher
        self.isExecutable = isExecutable
    }

    public func listVirtualDevices() async -> AndroidEmulatorVirtualDeviceListResult {
        guard isExecutable(emulatorPath) else {
            AppLogger.emulator.error("Android Emulator executable is unavailable")
            return .failure(.emulatorNotFound)
        }

        let result = await processRunner.run(
            executablePath: emulatorPath,
            arguments: ["-list-avds"]
        )

        guard result.succeeded else {
            let message = failureMessage(from: result)
            AppLogger.emulator.error("Could not list Android virtual devices: \(message, privacy: .public)")
            return .failure(.commandFailed(message))
        }

        let virtualDevices = AndroidVirtualDeviceParser.parse(
            String(decoding: result.standardOutput, as: UTF8.self)
        )
        AppLogger.emulator.debug("Found \(virtualDevices.count, privacy: .public) Android virtual devices")
        return .success(virtualDevices)
    }

    public func start(
        _ virtualDevice: AndroidVirtualDevice,
        mode: AndroidEmulatorStartMode = .quickBoot,
        onExit: ApplicationProcessExitHandler? = nil
    ) -> AndroidEmulatorLaunchResult {
        guard isExecutable(emulatorPath) else {
            AppLogger.emulator.error("Android Emulator executable is unavailable")
            return .failure(.emulatorNotFound)
        }

        do {
            try applicationLauncher.launch(
                executablePath: emulatorPath,
                arguments: startArguments(for: virtualDevice, mode: mode),
                environment: nil,
                onExit: onExit
            )
            AppLogger.emulator.info("Requested standalone Android Emulator start")
            return .launched
        } catch {
            let message = error.localizedDescription
            AppLogger.emulator.error("Could not start Android Emulator: \(message, privacy: .public)")
            return .failure(.launchFailed(message))
        }
    }

    public func stop(_ device: AndroidDevice) async -> AndroidEmulatorStopResult {
        let result = await processRunner.run(
            executablePath: adbPath,
            arguments: ["-s", device.serial, "emu", "kill"]
        )

        guard result.succeeded else {
            let message = failureMessage(from: result)
            AppLogger.emulator.error(
                "Could not stop Android Emulator \(device.serial, privacy: .public): \(message, privacy: .public)"
            )
            return .failure(.commandFailed(message))
        }

        AppLogger.emulator.info("Requested Android Emulator stop")
        return .stopped
    }

    private func startArguments(
        for virtualDevice: AndroidVirtualDevice,
        mode: AndroidEmulatorStartMode
    ) -> [String] {
        switch mode {
        case .quickBoot:
            ["-avd", virtualDevice.name]
        case .coldBoot:
            ["-avd", virtualDevice.name, "-no-snapshot-load"]
        case .wipeData:
            ["-avd", virtualDevice.name, "-wipe-data"]
        }
    }

    private func failureMessage(from result: ProcessResult) -> String {
        if result.wasCancelled {
            return "Listing installed Android Virtual Devices was cancelled."
        }

        if let failureDescription = result.failureDescription, !failureDescription.isEmpty {
            return "Could not start the Android Emulator: \(failureDescription)"
        }

        let standardError = String(decoding: result.standardError, as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if !standardError.isEmpty {
            return standardError
        }

        if let exitStatus = result.exitStatus {
            return "Android Emulator exited with status \(exitStatus)."
        }

        return "Android Emulator did not return a result."
    }
}

enum AndroidEmulatorConsoleParser {
    static func firstValue(from output: String) -> String? {
        for rawLine in output.split(whereSeparator: \.isNewline) {
            let line = String(rawLine).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !line.isEmpty, line != "OK", !line.hasPrefix("KO:") else {
                continue
            }
            return line
        }
        return nil
    }
}

enum AndroidVirtualDeviceParser {
    static func parse(_ output: String) -> [AndroidVirtualDevice] {
        var virtualDevices: [AndroidVirtualDevice] = []
        var seenNames = Set<String>()

        for rawLine in output.split(whereSeparator: \.isNewline) {
            let name = String(rawLine).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !name.isEmpty, seenNames.insert(name).inserted else {
                continue
            }
            virtualDevices.append(AndroidVirtualDevice(name: name))
        }

        return virtualDevices
    }
}
