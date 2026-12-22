import ADBuddyCore
import Foundation

struct EmulatorCreationService: Sendable {
    typealias Execute = EmulatorHelperClient.Execute
    let invocation: EmulatorHelperInvocation
    private let execute: Execute
    private var client: EmulatorHelperClient { EmulatorHelperClient(invocation: invocation, execute: execute) }

    init(invocation: EmulatorHelperInvocation, execute: @escaping Execute = { executable, arguments, environment in
        await ProcessRunner().run(executablePath: executable, arguments: arguments, identifier: UUID().uuidString, environment: environment, onStarted: nil)
    }) {
        self.invocation = invocation
        self.execute = execute
    }

    init(client: EmulatorHelperClient) {
        self.init(invocation: client.invocation, execute: client.execute)
    }

    @discardableResult
    func check(requiresCatalogs: Bool = true) async throws -> EmulatorHelperVersion {
        let leases = EmulatorLeaseControl.isAppleSilicon ? ["lease"] : []
        return try await client.check(capabilities: (requiresCatalogs ? ["catalog.profiles", "catalog.images"] : []) + leases)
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
        return try EmulatorHelperClient.decode(result)
    }
}
