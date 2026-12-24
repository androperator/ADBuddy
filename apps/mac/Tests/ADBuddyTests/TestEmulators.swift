import Foundation
@testable import ADBuddyCore

/// Answers as the test says, and keeps what was asked for.
final class TestEmulators: EmulatorControlling, @unchecked Sendable {
    enum Call: Equatable {
        case start(String, AndroidEmulatorStartMode, sdk: String, customized: String?)
        case stop(String)
        case delete(String)
        case clear(String)
    }

    private let lock = NSLock()
    private var current: VirtualDeviceListResult
    private var made: [Call] = []
    private var lists = 0
    private var measured = 0
    private var startAnswers: [Result<String, CommandLineToolError>] = []
    private var changeAnswer: Result<Void, CommandLineToolError> = .success(())
    private var waiting: [CheckedContinuation<Void, Never>] = []
    private var holds = false

    init(_ devices: [AndroidVirtualDevice] = []) {
        current = .success(devices)
    }

    var calls: [Call] { lock.withLock { made } }
    var listCount: Int { lock.withLock { lists } }
    var measureCount: Int { lock.withLock { measured } }

    var list: VirtualDeviceListResult {
        get { lock.withLock { current } }
        set { lock.withLock { current = newValue } }
    }

    /// The answers to starts, in order. The last one stays.
    func answerStarts(_ answers: Result<String, CommandLineToolError>...) {
        lock.withLock { startAnswers = answers }
    }

    func answerChanges(_ answer: Result<Void, CommandLineToolError>) {
        lock.withLock { changeAnswer = answer }
    }

    /// Keeps every answer back until `release`.
    func hold() { lock.withLock { holds = true } }

    func release() {
        let released = lock.withLock {
            holds = false
            defer { waiting = [] }
            return waiting
        }
        released.forEach { $0.resume() }
    }

    private func wait() async {
        await withCheckedContinuation { continuation in
            let goesOn = lock.withLock {
                if holds { waiting.append(continuation) }
                return !holds
            }
            if goesOn { continuation.resume() }
        }
    }

    func virtualDevices(measuresDisk: Bool) async -> VirtualDeviceListResult {
        let answer = lock.withLock {
            if measuresDisk { measured += 1 } else { lists += 1 }
            return current
        }
        await wait()
        return answer
    }

    func startEmulator(
        _ name: String, mode: AndroidEmulatorStartMode, sdk: AndroidSDK, customized: AndroidSDK?
    ) async -> Result<String, CommandLineToolError> {
        let answer = lock.withLock {
            made.append(.start(name, mode, sdk: sdk.rootPath, customized: customized?.rootPath))
            return startAnswers.count > 1 ? startAnswers.removeFirst() : startAnswers.first ?? .success("emulator-5554")
        }
        await wait()
        return answer
    }

    private func change(_ call: Call) async -> Result<Void, CommandLineToolError> {
        lock.withLock { made.append(call) }
        await wait()
        return lock.withLock { changeAnswer }
    }

    func stopEmulator(serial: String, sdk: AndroidSDK) async -> Result<Void, CommandLineToolError> {
        await change(.stop(serial))
    }

    func deleteEmulator(_ name: String, sdk: AndroidSDK) async -> Result<Void, CommandLineToolError> {
        await change(.delete(name))
    }

    func clearLease(of name: String, sdk: AndroidSDK) async -> Result<Void, CommandLineToolError> {
        await change(.clear(name))
    }
}
