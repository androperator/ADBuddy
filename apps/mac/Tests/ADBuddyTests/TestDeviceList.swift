import Foundation
@testable import ADBuddyCore

/// A device list that says what the test tells it to.
final class TestDeviceList: DeviceListing, @unchecked Sendable {
    private let lock = NSLock()
    private var latest: DeviceListResult?
    private var continuations: [AsyncStream<DeviceListResult>.Continuation] = []
    private var requestedSDKs: [AndroidSDK] = []
    private var canceled = 0

    init(_ devices: [AndroidDevice]? = nil) {
        latest = devices.map { .success($0) }
    }

    /// The SDK of every list that was asked for.
    var requests: [AndroidSDK] { lock.withLock { requestedSDKs } }
    var cancellations: Int { lock.withLock { canceled } }

    func devices(sdk: AndroidSDK) async -> DeviceListResult {
        lock.withLock {
            requestedSDKs.append(sdk)
            return latest ?? .success([])
        }
    }

    func deviceUpdates(sdk: AndroidSDK) -> AsyncStream<DeviceListResult> {
        AsyncStream { continuation in
            continuation.onTermination = { [weak self] reason in
                guard case .cancelled = reason, let self else { return }
                self.lock.withLock { self.canceled += 1 }
            }
            let latest = lock.withLock {
                requestedSDKs.append(sdk)
                continuations.append(continuation)
                return self.latest
            }
            if let latest { continuation.yield(latest) }
        }
    }

    func send(_ result: DeviceListResult) {
        let current = lock.withLock {
            latest = result
            return continuations.last
        }
        current?.yield(result)
    }

    /// Ends the current stream, as if the command had stopped.
    func end() {
        lock.withLock { continuations.last }?.finish()
    }
}

extension AndroidDevice {
    static func phone(serial: String = "serial", name: String = "Pixel 9") -> AndroidDevice {
        AndroidDevice(
            serial: serial, displayName: name, connectionState: .connected, kind: .physical,
            model: name.replacingOccurrences(of: " ", with: "_"), product: nil, deviceCodeName: nil, transportID: "1"
        )
    }

    static func emulator(
        serial: String = "emulator-5554", avd: String?, state: DeviceConnectionState = .connected
    ) -> AndroidDevice {
        AndroidDevice(
            serial: serial, displayName: avd ?? serial, connectionState: state, kind: .emulator,
            model: "sdk_gphone64_arm64", product: nil, deviceCodeName: "emu64a", transportID: "2",
            avd: avd.map { RunningAVD(name: $0, path: "/avds/\($0).avd") }
        )
    }
}
