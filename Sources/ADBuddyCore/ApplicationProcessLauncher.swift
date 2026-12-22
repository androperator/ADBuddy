@preconcurrency import Foundation

public typealias ApplicationProcessExitHandler = @Sendable (Int32, String) -> Void

public protocol ApplicationProcessLaunching: Sendable {
    /// A nil environment inherits ADBuddy's own.
    func launch(
        executablePath: String,
        arguments: [String],
        environment: [String: String]?,
        onExit: ApplicationProcessExitHandler?
    ) throws
}

public struct ApplicationProcessLauncher: ApplicationProcessLaunching {
    public init() {}

    public func launch(
        executablePath: String,
        arguments: [String],
        environment: [String: String]?,
        onExit: ApplicationProcessExitHandler?
    ) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: executablePath)
        process.arguments = arguments
        process.environment = environment
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        if let onExit {
            let file = FileManager.default.temporaryDirectory.appendingPathComponent("adbuddy-emulator-\(UUID()).log")
            try Data().write(to: file, options: .withoutOverwriting)
            defer { try? FileManager.default.removeItem(at: file) }
            let errorLog = try FileHandle(forUpdating: file)
            process.standardError = errorLog
            process.terminationHandler = { finishedProcess in
                defer { try? errorLog.close() }
                try? errorLog.seek(toOffset: 0)
                let data = (try? errorLog.read(upToCount: 16_384)) ?? Data()
                onExit(finishedProcess.terminationStatus, String(decoding: data, as: UTF8.self))
            }
            // The open descriptor remains usable after the temporary path is removed.
            try process.run()
            return
        }
        try process.run()
    }
}
