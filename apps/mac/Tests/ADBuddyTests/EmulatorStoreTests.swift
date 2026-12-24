import Observation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class EmulatorStoreTests: XCTestCase {
    private let sdk = AndroidSDK(rootPath: "/stock", adbPath: "/stock/platform-tools/adb", source: .androidHome)
    private let customized = AndroidSDK(rootPath: "/customized", adbPath: "/stock/platform-tools/adb", source: .androidHome)
    private let pixel = AndroidVirtualDevice(name: "Pixel", path: "/avds/Pixel.avd")
    private let running = AndroidDevice.emulator(avd: "Pixel")
    private let stale = EmulatorLease(state: .stale, holder: .init(purpose: "tests", owner: nil, expiresAt: nil), recoverable: true)

    // MARK: The list

    func testPollingShowsChangesAndLeavesTheRestAlone() async throws {
        let emulators = TestEmulators([pixel])
        let store = makeStore(emulators)
        store.start()
        defer { store.stopPolling() }
        try await wait { store.status == .ready }
        XCTAssertEqual(store.virtualDevices, [pixel])

        let unchanged = expectation(description: "Nothing changed")
        unchanged.isInverted = true
        withObservationTracking {
            _ = store.virtualDevices
            _ = store.status
        } onChange: {
            unchanged.fulfill()
        }
        store.refreshVirtualDevices()
        await fulfillment(of: [unchanged], timeout: 0.2)

        let fold = AndroidVirtualDevice(name: "Fold", path: "/avds/Fold.avd", lease: .init(state: .leased))
        emulators.list = .success([pixel, fold])
        try await wait(seconds: 8) { store.virtualDevices == [pixel, fold] }
    }

    func testAListThatFailsSaysWhy() async throws {
        let emulators = TestEmulators()
        emulators.list = .failure(.init(message: "No room."))
        let store = makeStore(emulators)
        store.refreshVirtualDevices()
        try await wait { store.status == .unavailable(.listFailed("No room.")) }
        XCTAssertEqual(store.virtualDevices, [])
    }

    func testDiskSpaceIsMeasuredAgainOnlyForNewAVDs() async throws {
        let emulators = TestEmulators([AndroidVirtualDevice(name: "Pixel", diskBytes: 4096)])
        let store = makeStore(emulators)
        store.refreshVirtualDevices()
        try await wait { store.virtualDevices.first?.diskBytes == 4096 }
        // The quick list does not have it, which is no news.
        emulators.list = .success([pixel])
        for _ in 0..<3 { try await refresh(store, emulators) }
        XCTAssertEqual(store.virtualDevices.first?.diskBytes, 4096)
        XCTAssertEqual(emulators.measureCount, 1)
        emulators.list = .success([pixel, AndroidVirtualDevice(name: "Fold", diskBytes: 1)])
        try await refresh(store, emulators)
        try await wait { store.virtualDevices.last?.diskBytes == 1 }
        XCTAssertEqual(emulators.measureCount, 2)
    }

    /// The main window may be closed, so nothing here is a view.
    func testRunningStatusFollowsTheDeviceListWithoutAView() async throws {
        let list = TestDeviceList()
        let deviceStore = DeviceStore(sdkLocator: locator, deviceList: list, mediaNotifier: NoNotifier())
        let store = makeStore(TestEmulators([pixel]))
        store.follow(deviceStore)
        deviceStore.followDevicesOfCurrentSDK()
        defer { deviceStore.stop() }
        store.refreshVirtualDevices()
        try await wait { store.virtualDevices.first?.status == .stopped }
        for _ in 0..<2 {
            list.send(.success([running]))
            try await wait { store.virtualDevices.first?.status == .running(running) }
            list.send(.success([]))
            try await wait { store.virtualDevices.first?.status == .stopped }
        }
    }

    func testOnlyReadyEmulatorsCountAsRunning() {
        let devices: [AndroidDevice] = [
            running, .emulator(serial: "emulator-5556", avd: "Fold", state: .offline), .emulator(serial: "emulator-5558", avd: nil), .phone(),
        ]
        XCTAssertEqual(devices.runningVirtualDevices, ["Pixel": running])
    }

    // MARK: Creating

    func testANewAVDCanBeStartedAtOnceAndSurvivesAnOlderList() async throws {
        let emulators = TestEmulators()
        emulators.hold()
        let store = makeStore(emulators)
        store.refreshVirtualDevices()
        try await wait { emulators.listCount == 1 }
        store.registerCreatedVirtualDevice(name: "Pixel")
        XCTAssertEqual(store.virtualDevices.map(\.status), [.stopped])
        store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        XCTAssertEqual(store.virtualDevices.map(\.status), [.starting])
        store.requestDelete(pixel)
        XCTAssertNil(store.deleteConfirmationVirtualDevice)
        await store.confirmDelete(pixel)
        XCTAssertEqual(store.deletionError, "The emulator is no longer stopped. Stop it before deleting.")

        emulators.list = .success([pixel])
        emulators.release()
        try await wait { store.virtualDevices.first?.path == pixel.path }
        XCTAssertEqual(emulators.calls, [.start("Pixel", .quickBoot, sdk: "/stock", customized: nil)])
    }

    // MARK: Starting

    func testAStartEndsWithTheEmulatorItNames() async throws {
        let emulators = TestEmulators([pixel])
        let store = try await readyStore(emulators)
        emulators.hold()
        store.start(pixel, mode: .coldBoot)
        XCTAssertEqual(store.virtualDevices.first?.status, .starting)
        XCTAssertEqual(store.feedback, .startRequested(pixel, .coldBoot))
        store.start(pixel)
        emulators.release()
        try await wait { store.virtualDevices.first?.status.runningDevice?.serial == "emulator-5554" }
        XCTAssertEqual(emulators.calls, [.start("Pixel", .coldBoot, sdk: "/stock", customized: nil)])
        // The device list knows better.
        store.updateRunningStatus(using: [running], sdk: sdk)
        XCTAssertEqual(store.virtualDevices.first?.status, .running(running))
        store.updateRunningStatus(using: [], sdk: sdk)
        XCTAssertEqual(store.virtualDevices.first?.status, .stopped)
    }

    func testWipingAlwaysUsesTheStockEmulator() async throws {
        let emulators = TestEmulators([pixel])
        let store = try await readyStore(emulators, appearance: customized)
        store.requestWipeDataAndStart(pixel)
        let asked = try XCTUnwrap(store.wipeDataConfirmationVirtualDevice)
        XCTAssertEqual(emulators.calls, [])
        store.confirmWipeDataAndStart(asked)
        try await wait { store.virtualDevices.first?.status.runningDevice != nil }
        XCTAssertEqual(emulators.calls, [.start("Pixel", .wipeData, sdk: "/stock", customized: nil)])
    }

    func testOnlyACustomizedEmulatorThatFailedByItselfIsReplacedByTheStockOne() async throws {
        let first = TestEmulators.Call.start("Pixel", .quickBoot, sdk: "/stock", customized: "/customized")
        let second = TestEmulators.Call.start("Pixel", .quickBoot, sdk: "/stock", customized: nil)
        for (code, end, isCustomized, retries, isShown) in [
            ("EMULATOR_START_FAILED", CommandLineToolError.EarlyEnd(wasUp: false, needsClearing: false), true, true, false),
            ("EMULATOR_START_FAILED", .init(wasUp: false, needsClearing: true), true, false, true),
            // Somebody closed it.
            ("EMULATOR_START_FAILED", .init(wasUp: true, needsClearing: false), true, false, false),
            ("EMULATOR_START_FAILED", .init(wasUp: true, needsClearing: true), true, false, true),
            // It may still run.
            ("EMULATOR_START_FAILED", nil, true, false, true),
            ("EMULATOR_BOOT_TIMEOUT", nil, true, false, true),
            ("LEASE_HELD", nil, true, false, true),
            ("EMULATOR_START_FAILED", .init(wasUp: false, needsClearing: false), false, false, true),
            ("EMULATOR_START_FAILED", .init(wasUp: true, needsClearing: false), false, false, false),
        ] as [(String, CommandLineToolError.EarlyEnd?, Bool, Bool, Bool)] {
            let emulators = TestEmulators([pixel])
            emulators.answerStarts(.failure(.init(code: code, message: "It ended.", earlyEnd: end)), .success("emulator-5554"))
            let store = try await readyStore(emulators, appearance: isCustomized ? customized : nil)
            var failures = 0
            store.start(pixel) { failures += 1 }
            try await wait { retries ? store.virtualDevices.first?.status.runningDevice != nil : store.virtualDevices.first?.status == .stopped }
            if isShown { try await wait { failures == 1 } } else { try await Task.sleep(for: .milliseconds(50)) }
            let name = "\(code) \(String(describing: end)) \(isCustomized)"
            XCTAssertEqual(emulators.calls, retries ? [first, second] : [isCustomized ? first : second], name)
            XCTAssertEqual(failures, isShown ? 1 : 0, name)
            XCTAssertEqual(store.feedback?.isSuccess, !isShown, name)
            XCTAssertEqual(store.feedback?.detail.contains("restore the emulator’s appearance"), end != nil && isCustomized && isShown, name)
        }
    }

    func testAFailedStockEmulatorIsNotTriedAgain() async throws {
        let emulators = TestEmulators([pixel])
        emulators.answerStarts(.failure(.init(
            code: "EMULATOR_START_FAILED", message: "It ended.", earlyEnd: .init(wasUp: false, needsClearing: false)
        )))
        let store = try await readyStore(emulators, appearance: customized)
        store.start(pixel)
        try await wait { store.feedback?.isSuccess == false }
        XCTAssertEqual(emulators.calls.count, 2)
        XCTAssertEqual(store.feedback, .failure(.launchFailed("It ended.")))
        XCTAssertEqual(store.virtualDevices.first?.status, .stopped)
    }

    func testASlowEmulatorThatIsThereIsNoFailure() async throws {
        let emulators = TestEmulators([pixel])
        let store = try await readyStore(emulators)
        emulators.hold()
        emulators.answerStarts(.failure(.init(code: "EMULATOR_BOOT_TIMEOUT", message: "Too slow.")))
        store.start(pixel)
        store.updateRunningStatus(using: [running], sdk: sdk)
        XCTAssertEqual(store.virtualDevices.first?.status, .running(running))
        emulators.release()
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(store.virtualDevices.first?.status, .running(running))
        XCTAssertEqual(store.feedback, .startRequested(pixel, .quickBoot))
    }

    func testARunningEmulatorSaysWhatWasNotDone() async throws {
        for (mode, words) in [(AndroidEmulatorStartMode.wipeData, "its data was not wiped"), (.coldBoot, "it was not cold booted")] {
            let emulators = TestEmulators([pixel])
            emulators.answerStarts(.failure(.init(code: "EMULATOR_ALREADY_RUNNING", message: "Pixel is running already.")))
            let store = try await readyStore(emulators)
            store.start(pixel, mode: mode)
            try await wait { store.feedback?.isSuccess == false }
            XCTAssertTrue(store.feedback?.detail.contains(words) == true)
        }
    }

    func testAnEmulatorOnItsWayOnlyNeedsPatience() async throws {
        for mode in [AndroidEmulatorStartMode.quickBoot, .coldBoot, .wipeData] {
            let emulators = TestEmulators([pixel])
            let message = "Pixel is starting or stopping. Try again in a minute."
            emulators.answerStarts(.failure(.init(code: "EMULATOR_ALREADY_RUNNING", message: message, isRetryable: true)))
            let store = try await readyStore(emulators)
            store.start(pixel, mode: mode)
            try await wait { store.feedback?.isSuccess == false }
            XCTAssertEqual(store.feedback, .failure(.blocked(message)))
        }
    }

    /// The device list can be late to notice that the first one ended.
    func testStaysStartingWhileTheStockEmulatorStarts() async throws {
        let emulators = TestEmulators([pixel])
        let store = try await readyStore(emulators, appearance: customized)
        emulators.answerStarts(.failure(.init(
            code: "EMULATOR_START_FAILED", message: "It ended.", earlyEnd: .init(wasUp: false, needsClearing: false)
        )), .success("emulator-5554"))
        emulators.hold()
        store.start(pixel)
        try await wait { emulators.calls.count == 1 }
        store.updateRunningStatus(using: [running], sdk: sdk)
        // The first one's answer, but not the second's.
        emulators.release()
        emulators.hold()
        try await wait { emulators.calls.count == 2 }
        store.updateRunningStatus(using: [], sdk: sdk)
        XCTAssertEqual(store.virtualDevices.first?.status, .starting)
        emulators.release()
        try await wait { store.virtualDevices.first?.status.runningDevice != nil }
    }

    func testStoppingAStartingEmulatorNeitherReportsNorRepeatsTheStart() async throws {
        let emulators = TestEmulators([pixel])
        let store = try await readyStore(emulators, appearance: customized)
        emulators.hold()
        emulators.answerStarts(.failure(.init(
            code: "EMULATOR_START_FAILED", message: "It ended.", earlyEnd: .init(wasUp: false, needsClearing: false)
        )))
        store.start(pixel)
        store.updateRunningStatus(using: [running], sdk: sdk)
        store.stop(pixel)
        XCTAssertEqual(store.virtualDevices.first?.status, .stopping(running))
        try await wait { emulators.calls.count == 2 }
        store.updateRunningStatus(using: [], sdk: sdk)
        emulators.release()
        try await wait { store.feedback == .stopRequested(pixel) }
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertEqual(emulators.calls.count, 2)
        XCTAssertEqual(store.feedback, .stopRequested(pixel))
        XCTAssertEqual(store.virtualDevices.first?.status, .stopped)
    }

    // MARK: Stopping and deleting

    func testARefusedStopKeepsTheEmulatorRunning() async throws {
        let emulators = TestEmulators([pixel])
        emulators.answerChanges(.failure(.init(code: "LEASE_HELD", message: "It is leased.")))
        let store = try await readyStore(emulators)
        store.updateRunningStatus(using: [running], sdk: sdk)
        store.stop(pixel)
        try await wait { store.feedback?.isSuccess == false }
        XCTAssertEqual(store.feedback, .failure(.blocked("It is leased.")))
        XCTAssertEqual(store.virtualDevices.first?.status, .running(running))
        XCTAssertEqual(emulators.calls, [.stop("emulator-5554")])
    }

    func testDeletingRemovesItOnlyIfItWorked() async throws {
        let emulators = TestEmulators([pixel])
        let store = try await readyStore(emulators)
        emulators.answerChanges(.failure(.init(code: "LEASE_HELD", message: "It is leased.")))
        store.requestDelete(pixel)
        XCTAssertEqual(store.deleteConfirmationVirtualDevice, pixel)
        await store.confirmDelete(pixel)
        XCTAssertEqual(store.deletionError, "It is leased.")
        XCTAssertEqual(store.virtualDevices.map(\.name), ["Pixel"])

        store.deletionError = nil
        emulators.answerChanges(.success(()))
        emulators.list = .success([])
        await store.confirmDelete(pixel)
        XCTAssertNil(store.deletionError)
        XCTAssertEqual(store.virtualDevices, [])
        XCTAssertEqual(store.deletingNames, [])
        XCTAssertEqual(emulators.calls, [.delete("Pixel"), .delete("Pixel")])
    }

    // MARK: Leases

    /// Only the lease records say whether clearing can work, not the refusal.
    func testClearIsOfferedOnlyIfTheRecordsSaySo() async throws {
        for lease in [stale, .init(state: .leased), .init(state: .reserved), .init(state: .corrupt, recordFiles: ["/a.json"]), nil] {
            let emulators = TestEmulators([pixel])
            emulators.answerStarts(.failure(.init(code: "LEASE_HELD", message: "It is leased.")))
            let store = try await readyStore(emulators)
            var leased = pixel
            leased.lease = lease
            emulators.list = .success([leased])
            store.start(pixel)
            try await wait { store.feedback?.isSuccess == false }
            let offers = lease?.recoverable == true
            XCTAssertEqual(store.feedback?.detail.contains("Clear Leftover Lease"), offers)
            XCTAssertEqual(store.virtualDevices.first?.lease, lease)
            store.requestClearLease(pixel)
            XCTAssertEqual(store.clearLeaseConfirmationVirtualDevice, offers ? pixel : nil)
        }
    }

    func testClearingRemovesTheRefusalAndTheLease() async throws {
        var leased = pixel
        leased.lease = stale
        let emulators = TestEmulators([leased])
        emulators.answerStarts(.failure(.init(code: "LEASE_HELD", message: "It is leased.")))
        let store = try await readyStore(emulators)
        store.start(leased)
        try await wait { store.feedback?.isSuccess == false }
        emulators.list = .success([pixel])
        await store.confirmClearLease(leased)
        XCTAssertNil(store.feedback)
        XCTAssertEqual(emulators.calls.last, .clear("Pixel"))
        try await wait { store.virtualDevices.first?.lease == nil }
    }

    func testAFailedClearSaysWhyAndDoesNotSuggestItAgain() async throws {
        let emulators = TestEmulators([pixel])
        emulators.answerChanges(.failure(.init(code: "LEASE_HELD", message: "It is leased.")))
        let store = try await readyStore(emulators)
        await store.confirmClearLease(pixel)
        XCTAssertEqual(store.feedback, .failure(.blocked("Pixel’s lease was not cleared. It is leased.")))
    }

    // MARK: Helpers

    private var locator: AndroidSDKLocator {
        AndroidSDKLocator(environment: ["ANDROID_HOME": "/stock"], pathExists: { _ in true }, isExecutable: { _ in true })
    }

    private func makeStore(_ emulators: TestEmulators, appearance: AndroidSDK? = nil) -> EmulatorStore {
        EmulatorStore(sdkLocator: locator, processRunner: NoProcesses(), emulators: emulators, appearanceSDK: { _ in appearance })
    }

    /// Its list is there, and no request is under way.
    private func readyStore(_ emulators: TestEmulators, appearance: AndroidSDK? = nil) async throws -> EmulatorStore {
        let store = makeStore(emulators, appearance: appearance)
        store.registerCreatedVirtualDevice(name: "Pixel")
        try await wait { store.status == .ready }
        return store
    }

    private func refresh(_ store: EmulatorStore, _ emulators: TestEmulators) async throws {
        let count = emulators.listCount
        store.refreshVirtualDevices()
        try await wait { emulators.listCount > count }
        try await Task.sleep(for: .milliseconds(30))
    }

    private func wait(
        seconds: Double = 5, _ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        for _ in 0..<Int(seconds * 100) where !condition() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }
}

private struct NoNotifier: SavedMediaNotifying {
    func notifyAboutSavedMedia(at fileURLs: [URL], kind: SavedMediaNotificationKind) async {}
    func notifyAboutFailedRecording(_ message: String) async {}
}

/// No emulator has a window.
private struct NoProcesses: ProcessRunning {
    func run(executablePath: String, arguments: [String]) async -> ProcessResult {
        ProcessResult(standardOutput: Data(), standardError: Data(), exitStatus: 0, durationMilliseconds: 0,
                      failureDescription: nil, wasCancelled: false)
    }
}
