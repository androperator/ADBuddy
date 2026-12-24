import Foundation
import Observation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class EmulatorStoreTests: XCTestCase {
    func testCreatedAVDHonorsCreateAndCreateThenStart() async throws {
        let sdk = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let emulator = sdk.appendingPathComponent("emulator/emulator")
        try FileManager.default.createDirectory(at: emulator.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: emulator)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: emulator.path)
        defer { try? FileManager.default.removeItem(at: sdk) }
        let store = EmulatorStore(
            sdkLocator: AndroidSDKLocator(environment: ["ANDROID_HOME": sdk.path], pathExists: { _ in true }, isExecutable: { _ in true }),
            processRunner: VirtualDevicePollingRunner(),
            applicationLauncher: CreationTestLauncher(),
            leases: .init(root: nil) { _ in throw EmulatorCreationError("unused") }
        )
        store.registerCreatedVirtualDevice(name: "New_TV")
        XCTAssertEqual(store.virtualDevices.first?.status, .stopped)
        store.requestDelete(AndroidVirtualDevice(name: "New_TV"))
        XCTAssertEqual(store.deleteConfirmationVirtualDevice?.name, "New_TV")
        store.deleteConfirmationVirtualDevice = nil
        store.registerCreatedVirtualDevice(name: "New_TV", startAfterCreation: true)
        XCTAssertEqual(store.virtualDevices.first?.name, "New_TV")
        XCTAssertEqual(store.virtualDevices.first?.status, .starting)
        store.registerCreatedVirtualDevice(name: "New_TV")
        XCTAssertEqual(store.virtualDevices.count, 1)
        store.requestDelete(AndroidVirtualDevice(name: "New_TV"))
        XCTAssertNil(store.deleteConfirmationVirtualDevice)
        await store.confirmDelete(AndroidVirtualDevice(name: "New_TV"))
        XCTAssertEqual(store.deletionError, "The emulator is no longer stopped. Stop it before deleting.")
        XCTAssertTrue(store.deletingNames.isEmpty)
    }

    func testNodeLoaderFailureRestoresStartControlAndExplainsRepair() async throws {
        let sdk = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let emulator = sdk.appendingPathComponent("emulator/emulator")
        try FileManager.default.createDirectory(at: emulator.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: emulator)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: emulator.path)
        defer { try? FileManager.default.removeItem(at: sdk) }
        let store = EmulatorStore(
            sdkLocator: AndroidSDKLocator(environment: ["ANDROID_HOME": sdk.path], pathExists: { _ in true }, isExecutable: { _ in true }),
            processRunner: VirtualDevicePollingRunner(),
            applicationLauncher: CreationTestLauncher(startupError: """
                dyld[123]: Library not loaded: /opt/homebrew/opt/simdjson/lib/libsimdjson.33.dylib
                  Referenced from: /opt/homebrew/Cellar/node/26.10.0_1/bin/node
                """),
            leases: .init(root: nil) { _ in throw EmulatorCreationError("unused") }
        )
        let device = AndroidVirtualDevice(name: "Pixel_9")
        store.registerCreatedVirtualDevice(name: device.name, startAfterCreation: true)
        XCTAssertEqual(store.virtualDevices.first?.status, .starting)
        for _ in 0..<100 where store.virtualDevices.first?.status != .stopped {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(store.virtualDevices.first?.status, .stopped)
        XCTAssertEqual(store.feedback?.isSuccess, false)
        XCTAssertTrue(store.feedback?.detail.contains("Repair…") == true)
        XCTAssertTrue(store.feedback?.detail.contains("libsimdjson.33.dylib") == true)

        store.start(device)
        XCTAssertEqual(store.virtualDevices.first?.status, .starting)
    }

    func testMissingAppearanceBackupRetriesStockWithSameColdBootArguments() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let stock = root.appendingPathComponent("stock")
        let customized = root.appendingPathComponent("custom")
        for sdk in [stock, customized] {
            let directory = sdk.appendingPathComponent("emulator")
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try Data().write(to: directory.appendingPathComponent("emulator"))
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: directory.appendingPathComponent("emulator").path)
        }
        let stockLaunched = expectation(description: "Stock emulator launched after the customized launcher exited")
        let launcher = FallbackTestLauncher(
            customized: customized.appendingPathComponent("emulator/emulator").path,
            stock: stock.appendingPathComponent("emulator/emulator").path,
            stockLaunched: stockLaunched
        )
        let store = EmulatorStore(
            sdkLocator: AndroidSDKLocator(environment: ["ANDROID_HOME": stock.path], pathExists: { _ in true }, isExecutable: { _ in true }),
            processRunner: VirtualDevicePollingRunner(),
            applicationLauncher: launcher,
            appearanceSDK: { sdk in AndroidSDK(rootPath: customized.path, adbPath: sdk.adbPath, source: sdk.source) },
            leases: .init(root: nil) { _ in throw EmulatorCreationError("unused") }
        )
        let avd = AndroidVirtualDevice(name: "Pixel_9")
        store.registerCreatedVirtualDevice(name: avd.name)
        store.start(avd, mode: .coldBoot)
        await fulfillment(of: [stockLaunched], timeout: 2)
        XCTAssertEqual(store.virtualDevices.first?.status, .starting)
        XCTAssertEqual(store.feedback, .startRequested(avd, .coldBoot))
    }

    func testCreationSurvivesDiscoveryStartedBeforeCreation() async throws {
        let sdk = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let emulator = sdk.appendingPathComponent("emulator/emulator")
        try FileManager.default.createDirectory(at: emulator.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: emulator)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: emulator.path)
        defer { try? FileManager.default.removeItem(at: sdk) }
        let started = expectation(description: "Pre-creation discovery started")
        let refreshed = expectation(description: "Fresh discovery follows stale result")
        let runner = DelayedCreationDiscoveryRunner(started: started, refreshed: refreshed)
        let store = EmulatorStore(
            sdkLocator: AndroidSDKLocator(environment: ["ANDROID_HOME": sdk.path], pathExists: { _ in true }, isExecutable: { _ in true }),
            processRunner: runner,
            applicationLauncher: CreationTestLauncher(),
            leases: .init(root: nil) { _ in throw EmulatorCreationError("unused") }
        )
        store.refreshVirtualDevices()
        await fulfillment(of: [started], timeout: 2)
        store.registerCreatedVirtualDevice(name: "New_TV", startAfterCreation: true)
        XCTAssertEqual(store.virtualDevices.first?.status, .starting)
        await runner.releaseOldDiscovery()
        await fulfillment(of: [refreshed], timeout: 2)
        for _ in 0..<100 where store.status != .ready {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(store.virtualDevices.map(\.name), ["New_TV"])
        XCTAssertEqual(store.virtualDevices.first?.status, .starting)
    }

    /// The main window may be closed, so nothing here is a view.
    func testRunningStatusFollowsTheDeviceListWithoutAView() async throws {
        let sdk = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let emulator = sdk.appendingPathComponent("emulator/emulator")
        try FileManager.default.createDirectory(at: emulator.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: emulator)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: emulator.path)
        defer { try? FileManager.default.removeItem(at: sdk) }
        let locator = AndroidSDKLocator(
            environment: ["ANDROID_HOME": sdk.path], pathExists: { _ in true }, isExecutable: { _ in true }
        )
        let list = TestDeviceList()
        let deviceStore = DeviceStore(sdkLocator: locator, deviceList: list, mediaNotifier: NoNotifier())
        let store = EmulatorStore(
            sdkLocator: locator,
            processRunner: VirtualDevicePollingRunner(),
            leases: .init(root: nil) { _ in throw EmulatorCreationError("unused") }
        )
        store.follow(deviceStore)
        deviceStore.followDevicesOfCurrentSDK()
        defer { deviceStore.stop() }
        store.refreshVirtualDevices()
        func wait(for status: AndroidVirtualDeviceStatus) async throws {
            for _ in 0..<500 where store.virtualDevices.first?.status != status {
                try await Task.sleep(for: .milliseconds(10))
            }
            XCTAssertEqual(store.virtualDevices.first?.status, status)
        }
        try await wait(for: .stopped)

        let running = AndroidDevice.emulator(avd: "Pixel_9")
        for _ in 0..<2 {
            list.send(.success([running]))
            try await wait(for: .running(running))
            list.send(.success([]))
            try await wait(for: .stopped)
        }
    }

    func testPollingDiscoversNewAVDsWithoutInvalidatingUnchangedPresentation() async throws {
        let sdk = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let emulator = sdk.appendingPathComponent("emulator/emulator")
        try FileManager.default.createDirectory(at: emulator.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: emulator)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: emulator.path)
        defer { try? FileManager.default.removeItem(at: sdk) }
        let runner = VirtualDevicePollingRunner()
        let store = EmulatorStore(
            sdkLocator: AndroidSDKLocator(
                environment: ["ANDROID_HOME": sdk.path],
                pathExists: { _ in true },
                isExecutable: { _ in true }
            ),
            processRunner: runner,
            leases: .init(root: nil) { _ in throw EmulatorCreationError("unused") }
        )
        store.start()
        defer { store.stopPolling() }
        for _ in 0..<100 where store.status != .ready {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(store.virtualDevices.map(\.name), ["Pixel_9"])

        let unchanged = expectation(description: "Unchanged refresh preserves presentation")
        unchanged.isInverted = true
        withObservationTracking {
            _ = store.virtualDevices
            _ = store.status
        } onChange: {
            unchanged.fulfill()
        }
        store.refreshVirtualDevices()
        await fulfillment(of: [unchanged], timeout: 0.2)

        await runner.addFold()
        for _ in 0..<600 where store.virtualDevices.count != 2 {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(store.virtualDevices.map(\.name), ["Pixel_9", "Pixel_10_Pro_Fold"])
        XCTAssertEqual(store.status, .ready)
    }
}

private struct NoNotifier: SavedMediaNotifying {
    func notifyAboutSavedMedia(at fileURLs: [URL], kind: SavedMediaNotificationKind) async {}
    func notifyAboutFailedRecording(_ message: String) async {}
}

private actor VirtualDevicePollingRunner: ProcessRunning {
    private var names = "Pixel_9\n"

    func addFold() {
        names += "Pixel_10_Pro_Fold\n"
    }

    func run(executablePath: String, arguments: [String]) async -> ProcessResult {
        ProcessResult(
            standardOutput: Data((arguments == ["-list-avds"] ? names : "").utf8),
            standardError: Data(),
            exitStatus: 0,
            durationMilliseconds: 0,
            failureDescription: nil,
            wasCancelled: false
        )
    }
}

private struct CreationTestLauncher: ApplicationProcessLaunching {
    var startupError: String?

    func launch(executablePath: String, arguments: [String], environment: [String: String]?, onExit: ApplicationProcessExitHandler?) throws {
        if let startupError { onExit?(1, startupError) }
    }
}

private actor DelayedCreationDiscoveryRunner: ProcessRunning {
    let started: XCTestExpectation
    let refreshed: XCTestExpectation
    private var pending: CheckedContinuation<Void, Never>?
    private var requests = 0

    init(started: XCTestExpectation, refreshed: XCTestExpectation) {
        self.started = started
        self.refreshed = refreshed
    }

    func run(executablePath: String, arguments: [String]) async -> ProcessResult {
        var output = ""
        if arguments == ["-list-avds"] {
            requests += 1
            if requests == 1 {
                await withCheckedContinuation { continuation in
                    pending = continuation
                    started.fulfill()
                }
            } else {
                output = "New_TV\n"
                refreshed.fulfill()
            }
        }
        return ProcessResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0,
                             durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
    }

    func releaseOldDiscovery() {
        pending?.resume()
        pending = nil
    }
}

private struct FallbackTestLauncher: ApplicationProcessLaunching {
    let customized: String
    let stock: String
    let stockLaunched: XCTestExpectation

    func launch(executablePath: String, arguments: [String], environment: [String: String]?, onExit: ApplicationProcessExitHandler?) throws {
        XCTAssertEqual(arguments, ["-avd", "Pixel_9", "-no-snapshot-load"])
        if executablePath == customized {
            onExit?(1, "Emulator naming configuration is missing or invalid.")
        } else {
            XCTAssertEqual(executablePath, stock)
            stockLaunched.fulfill()
        }
    }
}
