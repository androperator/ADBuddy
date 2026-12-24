@preconcurrency import Foundation
import Dispatch

enum StreamingProcessEvent: Equatable, Sendable {
    case standardOutput(Data)
    case terminated(exitStatus: Int32, standardError: Data)
    case launchFailed(String)
    case cancelled
}

protocol StreamingProcessRunning: Sendable {
    func stream(executablePath: String, arguments: [String]) -> AsyncStream<StreamingProcessEvent>
}

final class StreamingProcessRunner: StreamingProcessRunning, @unchecked Sendable {
    private static let maximumBufferedChunks = 256

    private let didReadChunk: @Sendable () -> Void

    /// - Parameter didReadChunk: Runs after a chunk leaves a pipe and before it is delivered.
    ///   Tests use it to hold a chunk there while the process exits.
    init(didReadChunk: @escaping @Sendable () -> Void = {}) {
        self.didReadChunk = didReadChunk
    }

    func stream(executablePath: String, arguments: [String]) -> AsyncStream<StreamingProcessEvent> {
        let controller = StreamingProcessController()
        let didReadChunk = didReadChunk

        return AsyncStream(bufferingPolicy: .bufferingNewest(Self.maximumBufferedChunks)) { continuation in
            continuation.onTermination = { @Sendable _ in
                controller.cancel()
            }

            DispatchQueue.global(qos: .userInitiated).async {
                Self.run(
                    executablePath: executablePath,
                    arguments: arguments,
                    controller: controller,
                    didReadChunk: didReadChunk,
                    continuation: continuation
                )
            }
        }
    }

    private static func run(
        executablePath: String,
        arguments: [String],
        controller: StreamingProcessController,
        didReadChunk: @escaping @Sendable () -> Void,
        continuation: AsyncStream<StreamingProcessEvent>.Continuation
    ) {
        guard !controller.isCancelled else {
            controller.finish(.cancelled, continuation: continuation)
            return
        }

        let process = Process()
        let standardOutput = Pipe()
        let standardError = Pipe()

        process.executableURL = URL(fileURLWithPath: executablePath)
        process.arguments = arguments
        process.standardOutput = standardOutput
        process.standardError = standardError

        let outputReader = ProcessPipeReader(standardOutput.fileHandleForReading, didReadChunk: didReadChunk) {
            continuation.yield(.standardOutput($0))
        }
        let errorReader = ProcessPipeReader(standardError.fileHandleForReading, didReadChunk: didReadChunk) {
            controller.appendStandardError($0)
        }
        outputReader.start()
        errorReader.start()

        process.terminationHandler = { finishedProcess in
            outputReader.finish()
            errorReader.finish()

            let event: StreamingProcessEvent
            if controller.isCancelled {
                event = .cancelled
            } else {
                event = .terminated(
                    exitStatus: finishedProcess.terminationStatus,
                    standardError: controller.standardError
                )
            }
            controller.finish(event, continuation: continuation)
        }

        do {
            try process.run()
            controller.register(process)
        } catch {
            outputReader.finish()
            errorReader.finish()
            controller.finish(.launchFailed(error.localizedDescription), continuation: continuation)
        }
    }
}

/// Delivers everything a process writes to one pipe, in order.
///
/// The lock covers each read together with its delivery, so `finish()` cannot return while
/// a chunk is read but not yet delivered.
private final class ProcessPipeReader: @unchecked Sendable {
    /// `FIONREAD` from `<sys/filio.h>`, a macro that Swift does not import. It reports how
    /// many bytes can be read without blocking.
    private static let readableByteCountRequest: UInt = 0x4004_667F

    private let handle: FileHandle
    private let didReadChunk: @Sendable () -> Void
    private let deliver: @Sendable (Data) -> Void
    private let lock = NSLock()
    private var finished = false

    init(
        _ handle: FileHandle,
        didReadChunk: @escaping @Sendable () -> Void,
        deliver: @escaping @Sendable (Data) -> Void
    ) {
        self.handle = handle
        self.didReadChunk = didReadChunk
        self.deliver = deliver
    }

    func start() {
        handle.readabilityHandler = { [self] _ in readAvailableData() }
    }

    /// Delivers what the pipe holds now, then stops reading. It does not wait for the end of
    /// the file, because a child of the exited process can keep the pipe open.
    func finish() {
        handle.readabilityHandler = nil

        lock.lock()
        defer { lock.unlock() }
        guard !finished else {
            return
        }
        finished = true

        var byteCount: CInt = 0
        guard ioctl(handle.fileDescriptor, Self.readableByteCountRequest, &byteCount) == 0, byteCount > 0,
              let data = try? handle.read(upToCount: Int(byteCount)), !data.isEmpty else {
            return
        }
        deliver(data)
    }

    private func readAvailableData() {
        lock.lock()
        defer { lock.unlock() }
        // `finish()` may have emptied the pipe since this call was scheduled, and reading an
        // empty pipe blocks while a child process keeps it open.
        guard !finished else {
            return
        }

        let data = handle.availableData
        guard !data.isEmpty else {
            handle.readabilityHandler = nil
            return
        }
        didReadChunk()
        deliver(data)
    }
}

private final class StreamingProcessController: @unchecked Sendable {
    private static let maximumStandardErrorBytes = 64 * 1_024

    private let lock = NSLock()
    private var process: Process?
    private var cancelled = false
    private var finished = false
    private var standardErrorData = Data()

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }

    var standardError: Data {
        lock.lock()
        defer { lock.unlock() }
        return standardErrorData
    }

    func register(_ process: Process) {
        lock.lock()
        let shouldTerminate = cancelled
        if !shouldTerminate {
            self.process = process
        }
        lock.unlock()

        if shouldTerminate, process.isRunning {
            process.terminate()
        }
    }

    func appendStandardError(_ data: Data) {
        guard !data.isEmpty else {
            return
        }

        lock.lock()
        defer { lock.unlock() }

        let remainingCapacity = Self.maximumStandardErrorBytes - standardErrorData.count
        guard remainingCapacity > 0 else {
            return
        }
        standardErrorData.append(data.prefix(remainingCapacity))
    }

    func cancel() {
        lock.lock()
        cancelled = true
        let process = process
        lock.unlock()

        if process?.isRunning == true {
            process?.terminate()
        }
    }

    func finish(
        _ event: StreamingProcessEvent,
        continuation: AsyncStream<StreamingProcessEvent>.Continuation
    ) {
        lock.lock()
        guard !finished else {
            lock.unlock()
            return
        }
        finished = true
        process = nil
        lock.unlock()

        continuation.yield(event)
        continuation.finish()
    }
}
