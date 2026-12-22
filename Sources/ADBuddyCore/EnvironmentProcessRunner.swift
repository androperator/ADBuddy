import Foundation

/// Runs every command with extra variables added to ADBuddy's own environment.
public struct EnvironmentProcessRunner: ProcessRunning {
    private let runner = ProcessRunner()
    private let environment: [String: String]

    public init(adding variables: [String: String]) {
        environment = ProcessInfo.processInfo.environment.merging(variables) { _, added in added }
    }

    public func run(executablePath: String, arguments: [String]) async -> ProcessResult {
        await runner.run(
            executablePath: executablePath,
            arguments: arguments,
            identifier: UUID().uuidString,
            environment: environment,
            onStarted: nil
        )
    }
}
