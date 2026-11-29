import Foundation

struct EmulatorHelperConfiguration: Sendable {
    let helperPath: String
    let nodePath: String
    let javaHome: String
}

struct EmulatorHelperInvocation: Sendable {
    let node: String
    let script: String
    let environment: [String: String]
    let usesBundledHelper: Bool

    init(node: String, script: String, environment: [String: String], usesBundledHelper: Bool = false) {
        self.node = node
        self.script = script
        self.environment = environment
        self.usesBundledHelper = usesBundledHelper
    }

    static func resolveNode(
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

    static func resolve(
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

struct EmulatorCreationService: Sendable {
    typealias Execute = @Sendable (String, [String], [String: String]) async -> ProcessResult
    let invocation: EmulatorHelperInvocation
    private let execute: Execute

    init(invocation: EmulatorHelperInvocation, execute: @escaping Execute = { executable, arguments, environment in
        await ProcessRunner().run(executablePath: executable, arguments: arguments, identifier: UUID().uuidString, environment: environment, onStarted: nil)
    }) {
        self.invocation = invocation
        self.execute = execute
    }

    func check(requiresCatalogs: Bool = true) async throws -> EmulatorHelperVersion {
        let node = await execute(invocation.node, ["--version"], invocation.environment)
        let versionText = String(decoding: node.standardOutput, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        guard node.succeeded, let major = Int(versionText.dropFirst().split(separator: ".").first ?? ""), major >= 24 else {
            throw EmulatorCreationError("The selected Node executable must be version 24 or newer. Update Settings → Emulators.", kind: .nodeRuntime)
        }
        let version: EmulatorHelperVersion = try await call(["--version"])
        guard version.name == "@androperator/emulator" else {
            throw EmulatorCreationError("The selected helper is not @androperator/emulator. Select a compatible helper or clear the override in Settings → Emulators.")
        }
        guard !requiresCatalogs || Set(version.capabilities ?? []).isSuperset(of: ["catalog.profiles", "catalog.images"]) else {
            throw EmulatorCreationError("The selected helper lacks required catalog.profiles and catalog.images capabilities. Select a catalog-capable build in Settings → Emulators or clear the override to use the bundled helper.")
        }
        AppLogger.emulator.info("Emulator helper \(version.version, privacy: .public) at \(invocation.script, privacy: .public), Node at \(invocation.node, privacy: .public)")
        return version
    }

    func profiles() async throws -> [EmulatorHardwareProfile] {
        let missingTools = ["AVDMANAGER_PATH", "SDKMANAGER_PATH"]
            .compactMap { invocation.environment[$0] }
            .filter { !FileManager.default.isExecutableFile(atPath: $0) }
        if !missingTools.isEmpty {
            let sdk = invocation.environment["ANDROID_HOME"] ?? ""
            throw EmulatorCreationError(
                "In Android Studio, open SDK Manager → SDK Tools and install Android SDK Command-line Tools (latest) for this SDK. Then choose Check Again.\n\nSDK: \(sdk)\nMissing or not executable: \(missingTools.joined(separator: ", "))",
                kind: .sdkCommandLineTools
            )
        }
        struct Result: Decodable, Sendable { let profiles: [EmulatorHardwareProfile] }
        let result: Result = try await call(["profiles"])
        return result.profiles
    }

    func images(includeDownloads: Bool) async throws -> [EmulatorSystemImage] {
        guard invocation.usesBundledHelper else {
            struct Result: Decodable, Sendable { let images: [EmulatorSystemImage] }
            let result: Result = try await call(includeDownloads ? ["images"] : ["images", "--installed"])
            return result.images
        }
        guard let sdkManager = invocation.environment["SDKMANAGER_PATH"] else {
            throw EmulatorCreationError("Couldn’t find sdkmanager in the selected Android SDK.", kind: .sdkCommandLineTools)
        }

        // The bundled helper can silently misclassify rows when it skips a heading after CR progress output.
        let arguments = includeDownloads ? ["--list"] : ["--list_installed"]
        let result = try await withThrowingTaskGroup(of: ProcessResult.self) { group in
            group.addTask { await execute(sdkManager, arguments, invocation.environment) }
            group.addTask {
                try await Task.sleep(for: .seconds(120))
                throw EmulatorCreationError("sdkmanager took too long to list Android system images. Check the connection and retry.")
            }
            defer { group.cancelAll() }
            guard let result = try await group.next() else { throw CancellationError() }
            return result
        }
        guard result.succeeded else {
            if result.wasCancelled { throw CancellationError() }
            let detail = String(decoding: result.standardError, as: UTF8.self)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let reason = result.failureDescription ?? (detail.isEmpty ? "sdkmanager exited with status \(result.exitStatus ?? -1)." : detail)
            throw EmulatorCreationError("Couldn’t list Android system images. \(reason)")
        }
        let output = String(decoding: result.standardOutput, as: UTF8.self)
        return try SDKManagerImageCatalog.parse(output, includeDownloads: includeDownloads)
    }

    func create(_ request: EmulatorCreationRequest) async throws {
        try request.validate(existingNames: [])
        struct Result: Decodable, Sendable { let name: String; let exists: Bool }
        AppLogger.emulator.info("Creating Android virtual device through emulator helper")
        let result: Result = try await call(request.arguments)
        guard result.exists, result.name == request.name else {
            throw EmulatorCreationError("The helper did not confirm the new emulator. Refresh the emulator list before retrying.")
        }
    }

    func delete(name: String) async throws {
        struct Result: Decodable, Sendable { let avdName: String; let deleted: Bool }
        let result: Result = try await call(["delete", name])
        guard result.deleted, result.avdName == name else {
            throw EmulatorCreationError("The helper did not confirm deletion. Refresh the emulator list before retrying.")
        }
    }

    func call<Value: Decodable & Sendable>(_ arguments: [String]) async throws -> Value {
        let result: ProcessResult
        if arguments.first == "dhu-start" {
            guard FileManager.default.isExecutableFile(atPath: DesktopHeadUnitInputProtection.executable) else {
                throw EmulatorCreationError("Android Auto cannot start because macOS input protection is unavailable. ADBuddy will not launch it without that protection.")
            }
            result = await execute(
                DesktopHeadUnitInputProtection.executable,
                DesktopHeadUnitInputProtection.arguments(invocation: invocation, command: arguments),
                invocation.environment
            )
            if !result.succeeded, result.standardOutput.isEmpty, !result.wasCancelled {
                let detail = result.failureDescription ?? String(decoding: result.standardError, as: UTF8.self)
                throw EmulatorCreationError("Android Auto could not start with macOS input protection. \(String(detail.prefix(1500)))")
            }
        } else {
            result = await execute(invocation.node, [invocation.script] + arguments, invocation.environment)
        }
        return try Self.decode(result)
    }

    static func decode<Value: Decodable & Sendable>(_ result: ProcessResult) throws -> Value {
        guard let envelope = try? JSONDecoder().decode(HelperEnvelope<Value>.self, from: result.standardOutput), envelope.protocolVersion == 1 else {
            let detail = result.failureDescription ?? String(decoding: result.standardError, as: UTF8.self)
            throw EmulatorCreationError("The emulator helper returned an invalid protocol response. Select a protocol version 1 helper or clear the override in Settings → Emulators. \(String(detail.prefix(1500)))")
        }
        guard result.succeeded, envelope.ok, let data = envelope.data else {
            throw EmulatorCreationError(envelope.error?.message ?? result.failureDescription ?? "The emulator helper failed. Check Settings → Emulators and retry.")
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
private struct HelperFailure: Decodable { let message: String }
