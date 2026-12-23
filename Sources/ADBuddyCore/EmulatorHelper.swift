import Foundation

public struct EmulatorHelperConfiguration: Sendable {
    public let helperPath: String
    public let nodePath: String
    public let javaHome: String

    public init(helperPath: String, nodePath: String, javaHome: String) {
        self.helperPath = helperPath
        self.nodePath = nodePath
        self.javaHome = javaHome
    }
}

public struct EmulatorHelperInvocation: Sendable {
    public let node: String
    public let script: String
    public let environment: [String: String]
    public let usesBundledHelper: Bool

    public init(node: String, script: String, environment: [String: String], usesBundledHelper: Bool = false) {
        self.node = node
        self.script = script
        self.environment = environment
        self.usesBundledHelper = usesBundledHelper
    }

    public static func resolveNode(
        nodePath: String,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        standardNodeDirectories: [String] = ["/opt/homebrew/bin", "/usr/local/bin"]
    ) throws -> (String, [String]) {
        let files = FileManager.default
        func expanded(_ path: String) -> String { (path as NSString).expandingTildeInPath }
        var directories = (environment["PATH"] ?? "").split(separator: ":").map(String.init)
        directories += standardNodeDirectories + [home.appendingPathComponent(".volta/bin").path]
        let nvm = home.appendingPathComponent(".nvm/versions/node")
        let versions = (try? files.contentsOfDirectory(at: nvm, includingPropertiesForKeys: nil)) ?? []
        directories += versions.sorted {
            $0.lastPathComponent.compare($1.lastPathComponent, options: .numeric) == .orderedDescending
        }.map { $0.appendingPathComponent("bin").path }
        let explicitNode = nodePath.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidates = explicitNode.isEmpty ? directories.map { "\($0)/node" } : [expanded(explicitNode)]
        guard let node = candidates.first(where: files.isExecutableFile(atPath:)) else {
            throw EmulatorCreationError("Node.js is required. Install Node, or set its executable in Settings → Emulators. The selected Node override must exist and be executable.", kind: .nodeRuntime)
        }
        return (node, directories)
    }

    public static func resolve(
        configuration: EmulatorHelperConfiguration,
        sdk: AndroidSDK,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        bundleURL: URL = Bundle.main.bundleURL,
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        standardNodeDirectories: [String] = ["/opt/homebrew/bin", "/usr/local/bin"]
    ) throws -> Self {
        let files = FileManager.default
        func expanded(_ path: String) -> String { (path as NSString).expandingTildeInPath }
        let (node, directories) = try resolveNode(nodePath: configuration.nodePath, environment: environment, home: home, standardNodeDirectories: standardNodeDirectories)
        let override = configuration.helperPath.trimmingCharacters(in: .whitespacesAndNewlines)
        var script = override.isEmpty
            ? bundleURL.appendingPathComponent("Contents/Resources/Emulator/package/dist/cli.js").path
            : expanded(override)
        var isDirectory: ObjCBool = false
        if files.fileExists(atPath: script, isDirectory: &isDirectory), isDirectory.boolValue {
            script = URL(fileURLWithPath: script).appendingPathComponent("dist/cli.js").path
        }
        guard files.isReadableFile(atPath: script) else {
            throw EmulatorCreationError("Emulator helper is missing or unbuilt: \(script). Build the selected checkout, clear the helper override in Settings → Emulators, or reinstall ADBuddy if the bundled helper is missing.")
        }
        var childEnvironment = environment
        // The helper only understands ANDROID_AVD_HOME; SDK tools also honor ANDROID_USER_HOME.
        if (environment["ANDROID_AVD_HOME"] ?? "").isEmpty,
           let userHome = environment["ANDROID_USER_HOME"], !userHome.isEmpty {
            childEnvironment["ANDROID_AVD_HOME"] = URL(fileURLWithPath: userHome)
                .appendingPathComponent("avd", isDirectory: true).path
        }
        childEnvironment["PATH"] = ([URL(fileURLWithPath: node).deletingLastPathComponent().path] + directories + ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]).joined(separator: ":")
        childEnvironment["ANDROID_HOME"] = sdk.rootPath
        childEnvironment["ANDROID_SDK_ROOT"] = sdk.rootPath
        childEnvironment["ADB_PATH"] = sdk.adbPath
        childEnvironment["EMULATOR_PATH"] = "\(sdk.rootPath)/emulator/emulator"
        let commandLineTools = URL(fileURLWithPath: sdk.rootPath).appendingPathComponent("cmdline-tools")
        let latest = commandLineTools.appendingPathComponent("latest/bin")
        let versions = (try? files.contentsOfDirectory(atPath: commandLineTools.path)) ?? []
        let versionedBins = versions
            .filter { $0.first?.isNumber == true }
            .sorted { $0.compare($1, options: .numeric) == .orderedDescending }
            .map { commandLineTools.appendingPathComponent("\($0)/bin") }
        let tools = ["sdkmanager", "avdmanager"]
        let toolDirectory = ([latest] + versionedBins).first { bin in
            tools.allSatisfy { files.isExecutableFile(atPath: bin.appendingPathComponent($0).path) }
        } ?? latest
        childEnvironment["SDKMANAGER_PATH"] = toolDirectory.appendingPathComponent("sdkmanager").path
        childEnvironment["AVDMANAGER_PATH"] = toolDirectory.appendingPathComponent("avdmanager").path
        let java = configuration.javaHome.trimmingCharacters(in: .whitespacesAndNewlines)
        if !java.isEmpty {
            childEnvironment["JAVA_HOME"] = expanded(java)
        } else if childEnvironment["JAVA_HOME"] == nil {
            let applications = [URL(fileURLWithPath: "/Applications"), home.appendingPathComponent("Applications")]
            let runtimes = applications.map { $0.appendingPathComponent("Android Studio.app/Contents/jbr/Contents/Home") }
            childEnvironment["JAVA_HOME"] = runtimes.first {
                files.isExecutableFile(atPath: $0.appendingPathComponent("bin/java").path)
            }?.path
        }
        return Self(node: node, script: URL(fileURLWithPath: script).resolvingSymlinksInPath().path,
                    environment: childEnvironment, usesBundledHelper: override.isEmpty)
    }
}

public struct EmulatorHelperVersion: Decodable, Sendable {
    public let name: String
    public let version: String
    public let capabilities: [String]?
}

public struct EmulatorCreationError: LocalizedError, Sendable {
    public enum Kind: Sendable { case general, nodeRuntime, sdkCommandLineTools, alreadyRunning }
    public let message: String
    public let kind: Kind
    /// The helper's error code and details, when the helper reported the failure.
    public let code: String?
    public let details: EmulatorHelperErrorDetails

    public init(
        _ message: String,
        kind: Kind = .general,
        code: String? = nil,
        details: EmulatorHelperErrorDetails = EmulatorHelperErrorDetails()
    ) {
        self.message = message
        self.kind = kind
        self.code = code
        self.details = details
    }

    public var errorDescription: String? { message }
}

/// The parts of a helper error that ADBuddy acts on. Fields of an unexpected type read as absent.
public struct EmulatorHelperErrorDetails: Decodable, Equatable, Sendable {
    public var avd: String?
    public var phone: String?
    public var serial: String?
    /// The emulator that was being created or deleted, and what the SDK tool reported.
    public var name: String?
    public var stderr: String?
    public var log: String?
    /// The record that blocked the action.
    public var file: String?
    /// The emulator exited while it was starting.
    public var exited = false
    /// Only clearing the leftover record lets this emulator start again.
    public var recover = false
    public var holder: EmulatorLeaseHolder?

    public init(avd: String? = nil, log: String? = nil, exited: Bool = false, recover: Bool = false, holder: EmulatorLeaseHolder? = nil) {
        self.avd = avd
        self.log = log
        self.exited = exited
        self.recover = recover
        self.holder = holder
    }

    private enum Key: String, CodingKey { case avd, phone, serial, name, stderr, log, file, exited, recover, holder }

    public init(from decoder: Decoder) throws {
        guard let values = try? decoder.container(keyedBy: Key.self) else { return }
        avd = try? values.decode(String.self, forKey: .avd)
        phone = try? values.decode(String.self, forKey: .phone)
        serial = try? values.decode(String.self, forKey: .serial)
        name = try? values.decode(String.self, forKey: .name)
        stderr = try? values.decode(String.self, forKey: .stderr)
        log = try? values.decode(String.self, forKey: .log)
        file = try? values.decode(String.self, forKey: .file)
        exited = (try? values.decode(Bool.self, forKey: .exited)) ?? false
        recover = (try? values.decode(Bool.self, forKey: .recover)) ?? false
        holder = try? values.decode(EmulatorLeaseHolder.self, forKey: .holder)
    }
}

/// Runs `@androperator/emulator` commands and decodes their JSON envelope.
public struct EmulatorHelperClient: Sendable {
    public typealias Execute = @Sendable (String, [String], [String: String]) async -> ProcessResult
    public let invocation: EmulatorHelperInvocation
    public let execute: Execute

    public init(invocation: EmulatorHelperInvocation, execute: @escaping Execute = { executable, arguments, environment in
        await ProcessRunner().run(executablePath: executable, arguments: arguments, identifier: UUID().uuidString, environment: environment, onStarted: nil)
    }) {
        self.invocation = invocation
        self.execute = execute
    }

    func replacing(_ invocation: EmulatorHelperInvocation) -> EmulatorHelperClient {
        EmulatorHelperClient(invocation: invocation, execute: execute)
    }

    @discardableResult
    public func check(capabilities required: [String]) async throws -> EmulatorHelperVersion {
        let node = await execute(invocation.node, ["--version"], invocation.environment)
        let versionText = String(decoding: node.standardOutput, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        guard node.succeeded, let major = Int(versionText.dropFirst().split(separator: ".").first ?? ""), major >= 24 else {
            throw EmulatorCreationError("The selected Node executable must be version 24 or newer. Update Settings → Emulators.", kind: .nodeRuntime)
        }
        let version: EmulatorHelperVersion = try await call(["--version"])
        guard version.name == "@androperator/emulator" else {
            throw EmulatorCreationError("The selected helper is not @androperator/emulator. Select a compatible helper or clear the override in Settings → Emulators.")
        }
        let missing = required.filter { !(version.capabilities ?? []).contains($0) }
        guard missing.isEmpty else {
            throw EmulatorCreationError("The selected helper lacks required \(missing.joined(separator: " and ")) capabilities. Select a compatible build in Settings → Emulators or clear the override to use the bundled helper. On a Mac with Apple silicon, Node must be the Apple silicon version.")
        }
        AppLogger.emulator.info("Emulator helper \(version.version, privacy: .public) at \(invocation.script, privacy: .public), Node at \(invocation.node, privacy: .public)")
        return version
    }

    public func call<Value: Decodable & Sendable>(_ arguments: [String]) async throws -> Value {
        try Self.decode(await execute(invocation.node, [invocation.script] + arguments, invocation.environment))
    }

    public static func decode<Value: Decodable & Sendable>(_ result: ProcessResult) throws -> Value {
        guard let envelope = try? JSONDecoder().decode(HelperEnvelope<Value>.self, from: result.standardOutput), envelope.protocolVersion == 1 else {
            let detail = result.failureDescription ?? String(decoding: result.standardError, as: UTF8.self)
            throw EmulatorCreationError("The emulator helper returned an invalid protocol response. Select a protocol version 1 helper or clear the override in Settings → Emulators. \(String(detail.prefix(1500)))")
        }
        guard result.succeeded, envelope.ok, let data = envelope.data else {
            let failure = envelope.error
            let message = failure?.message ?? result.failureDescription ?? "The emulator helper failed. Check Settings → Emulators and retry."
            let details = failure?.details ?? EmulatorHelperErrorDetails()
            throw EmulatorCreationError(
                EmulatorLeaseMessage.text(code: failure?.code, message: message, details: details) ?? message,
                code: failure?.code, details: details
            )
        }
        return data
    }
}

private struct HelperEnvelope<Value: Decodable>: Decodable {
    let protocolVersion: Int
    let ok: Bool
    let data: Value?
    let error: HelperFailure?
}

private struct HelperFailure: Decodable {
    let code: String?
    let message: String
    let details: EmulatorHelperErrorDetails?
}
