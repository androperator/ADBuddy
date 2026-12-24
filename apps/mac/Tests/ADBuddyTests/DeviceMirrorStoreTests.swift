import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class DeviceMirrorStoreTests: XCTestCase {
    func testRepeatedOpenReusesSessionAndNormalCloseAllowsReopening() async {
        let backend = FakeMirrorBackend()
        var activated: [Int32] = []
        var failures: [String] = []
        let store = DeviceMirrorStore(backend: backend, activate: { activated.append($0) },
                                      reportFailure: { failures.append($0) })
        let device = device("one")
        store.open(device: device, sdk: sdk)
        store.open(device: device, sdk: sdk)
        await wait { backend.starts.count == 1 }
        store.open(device: device, sdk: sdk)
        XCTAssertEqual(activated, [42])
        XCTAssertEqual(backend.starts, ["one"])
        backend.finished.insert("one")
        await wait { store.activeSerials.isEmpty }
        XCTAssertTrue(failures.isEmpty)
        backend.finished.remove("one")
        store.open(device: device, sdk: sdk)
        await wait { backend.starts.count == 2 }
        await store.stopAll()
        XCTAssertTrue(store.activeSerials.isEmpty)
        XCTAssertTrue(failures.isEmpty)
    }

    func testShutdownCancelsEveryDeviceIncludingPendingLaunch() async {
        let backend = FakeMirrorBackend()
        var failures: [String] = []
        let store = DeviceMirrorStore(backend: backend, reportFailure: { failures.append($0) })
        store.open(device: device("one"), sdk: sdk)
        store.open(device: device("two"), sdk: sdk)
        await store.stopAll()
        XCTAssertTrue(store.activeSerials.isEmpty)
        XCTAssertTrue(failures.isEmpty)
        store.open(device: device("three"), sdk: sdk)
        XCTAssertTrue(store.activeSerials.isEmpty)
    }

    func testFailureClearsSessionAndReportsDeviceAndDiagnostics() async {
        let backend = FakeMirrorBackend()
        backend.failure = .init(code: "DEVICE_NOT_READY", message: "one was disconnected.")
        backend.finished.insert("one")
        var failures: [String] = []
        let store = DeviceMirrorStore(backend: backend, reportFailure: { failures.append($0) })
        store.open(device: device("one"), sdk: sdk)
        await wait { !failures.isEmpty }
        XCTAssertTrue(store.activeSerials.isEmpty)
        XCTAssertTrue(failures.first?.contains("Phone one") == true)
        XCTAssertTrue(failures.first?.contains("disconnected") == true)
    }

    func testUnavailableDeviceAndMissingSDKDoNotLaunch() {
        let backend = FakeMirrorBackend()
        var failures: [String] = []
        let store = DeviceMirrorStore(backend: backend, reportFailure: { failures.append($0) })
        store.open(device: device("one", state: .unauthorized), sdk: sdk)
        store.open(device: device("two"), sdk: nil)
        XCTAssertEqual(failures.count, 2)
        XCTAssertTrue(backend.starts.isEmpty)
        XCTAssertTrue(store.activeSerials.isEmpty)
    }

    func testSomebodyElsesDeviceIsMirroredOnlyAsChosen() async {
        for (choice, expected) in [
            (LeasedDeviceChoice.viewOnly, [DeviceAccess.control, .viewOnly]),
            (.continueAnyway, [.control, .controlDespiteLease]),
            (.cancel, [.control]),
        ] {
            let backend = FakeMirrorBackend()
            backend.leaseRefusal = .init(code: "LEASE_HELD", message: "one is leased for tests.")
            var questions: [String] = []
            var failures: [String] = []
            let list = TestDeviceList([device("one")])
            let store = DeviceMirrorStore(backend: backend, deviceList: list, askAboutLease: { name, reason in
                questions.append("\(name): \(reason)")
                return choice
            }, reportFailure: { failures.append($0) })
            store.open(device: device("one"), sdk: sdk)
            await wait { backend.accesses.count == expected.count && !questions.isEmpty }
            XCTAssertEqual(backend.accesses, expected)
            backend.finished.insert("one")
            await wait { store.activeSerials.isEmpty }
            XCTAssertEqual(questions, ["Phone one: one is leased for tests."])
            XCTAssertTrue(failures.isEmpty)
        }
    }

    func testMirrorsNoOtherDeviceThanTheOneThatWasAskedAbout() async {
        let backend = FakeMirrorBackend()
        backend.leaseRefusal = .init(code: "LEASE_HELD", message: "one is leased for tests.")
        var failures: [String] = []
        let store = DeviceMirrorStore(
            backend: backend, deviceList: TestDeviceList([]), askAboutLease: { _, _ in .continueAnyway },
            reportFailure: { failures.append($0) }
        )
        store.open(device: device("one"), sdk: sdk)
        await wait { failures.count == 1 }
        XCTAssertEqual(backend.accesses, [.control])
        XCTAssertTrue(failures[0].contains("disconnected or replaced"))
        XCTAssertTrue(store.activeSerials.isEmpty)
    }

    func testAsksOnlyOnceAndOnlyAboutLeases() async {
        let backend = FakeMirrorBackend()
        backend.failure = .init(code: "MIRROR_FAILED", message: "No picture.")
        backend.finished.insert("one")
        var failures: [String] = []
        let store = DeviceMirrorStore(backend: backend, askAboutLease: { _, _ in
            XCTFail("This is not about a lease")
            return .cancel
        }, reportFailure: { failures.append($0) })
        store.open(device: device("one"), sdk: sdk)
        await wait { failures.count == 1 }
        XCTAssertEqual(backend.accesses, [.control])
    }

    func testQuittingAsksNothing() async {
        let backend = FakeMirrorBackend()
        let store = DeviceMirrorStore(backend: backend, askAboutLease: { _, _ in
            XCTFail("The app is quitting")
            return .cancel
        }, reportFailure: { _ in XCTFail("The app is quitting") })
        store.open(device: device("one"), sdk: sdk)
        await wait { backend.starts.count == 1 }
        backend.failure = .init(code: "LEASE_HELD", message: "Leased.")
        await store.stopAll()
        XCTAssertTrue(store.activeSerials.isEmpty)
    }

    private let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/platform-tools/adb", source: .androidHome)

    private func device(_ serial: String, state: DeviceConnectionState = .connected) -> AndroidDevice {
        AndroidDevice(serial: serial, displayName: "Phone \(serial)", connectionState: state,
                      kind: .physical, model: nil, product: nil, deviceCodeName: nil, transportID: nil)
    }

    private func wait(until condition: () -> Bool) async {
        for _ in 0..<200 {
            if condition() { return }
            try? await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertTrue(condition(), "Mirror state did not settle")
    }
}

@MainActor
private final class FakeMirrorBackend: DeviceMirroring {
    var starts: [String] = []
    var finished: Set<String> = []
    var accesses: [DeviceAccess] = []
    /// What anyone who wants control is told.
    var leaseRefusal: CommandLineToolError?
    var failure: CommandLineToolError?

    func mirror(device serial: String, sdk: AndroidSDK, access: DeviceAccess,
                onStarted: @escaping @MainActor @Sendable (Int32) -> Void) async -> MirrorResult {
        starts.append(serial)
        accesses.append(access)
        if access == .control, let leaseRefusal { return .failure(leaseRefusal) }
        onStarted(42)
        while !finished.contains(serial), !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(1))
        }
        return failure.map { .failure($0) } ?? .success(())
    }
}
