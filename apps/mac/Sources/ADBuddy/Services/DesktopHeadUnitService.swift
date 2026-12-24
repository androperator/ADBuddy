import ADBuddyCore
import Foundation

/// Runs the emulator helper's commands for Android Auto. Everything else is up to `adbuddy`.
struct DesktopHeadUnitService: Sendable {
    typealias Execute = EmulatorHelperClient.Execute
    let invocation: EmulatorHelperInvocation
    private let execute: Execute
    private var client: EmulatorHelperClient { EmulatorHelperClient(invocation: invocation, execute: execute) }

    init(invocation: EmulatorHelperInvocation, execute: @escaping Execute = { executable, arguments, environment in
        await ProcessRunner().run(executablePath: executable, arguments: arguments, environment: environment)
    }) {
        self.invocation = invocation
        self.execute = execute
    }

    @discardableResult
    func check() async throws -> EmulatorHelperVersion {
        try await client.check(capabilities: ["dhu"] + (isAppleSilicon ? ["lease"] : []))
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

/// True for an Intel build of ADBuddy under Rosetta too.
private let isAppleSilicon: Bool = {
    var value: Int32 = 0
    var size = MemoryLayout<Int32>.size
    return sysctlbyname("hw.optional.arm64", &value, &size, nil, 0) == 0 && value == 1
}()
