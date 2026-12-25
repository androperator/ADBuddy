import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class DesktopHeadUnitTests: XCTestCase {
    private lazy var backend = FakeAndroidAuto()
    private let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/adb", source: .standardLocation)
    private var questions: [String] = []

    private func store(continuing: Bool? = nil) -> DesktopHeadUnitStore {
        DesktopHeadUnitStore(backend: backend, leaseQuestion: LeaseQuestion { [unowned self] name, reason in
            questions.append("\(name): \(reason)")
            if continuing == nil { XCTFail("Nobody should be asked") }
            return continuing ?? false
        })
    }

    private func device(_ serial: String = "phone") -> AndroidDevice {
        AndroidDevice(serial: serial, displayName: "My \(serial)", connectionState: .connected, kind: .physical,
                      model: nil, product: nil, deviceCodeName: nil, transportID: nil)
    }

    private func wait(_ file: StaticString = #filePath, _ line: UInt = #line, until condition: () -> Bool) async {
        for _ in 0..<1_000 {
            if condition() { return }
            try? await Task.sleep(for: .milliseconds(5))
        }
        XCTFail("It did not happen", file: file, line: line)
    }

    func testAndroidAutoIsAvailableWithoutAVDCatalogAndDoesNotSelectAVDInputs() {
        let store = EmulatorCreationStore()
        XCTAssertTrue(store.availableHardwareTypes.contains(.androidAuto))
        store.hardwareType = .androidAuto
        store.selectHardwareType()
        XCTAssertNil(store.selectedProfile)
        XCTAssertNil(store.selectedImage)
        XCTAssertTrue(store.availableImages.isEmpty)
    }

    func testSaysWhichAppsCanStart() {
        for (app, canStart) in [
            (AndroidAutoApp(version: nil), false),
            (.init(version: "1.2-stub", isStub: true), false),
            (.init(version: "14", serverRunning: false), false),
            (.init(version: "14", serverRunning: true), true),
            // Not every device says.
            (.init(version: "14"), true),
        ] {
            XCTAssertEqual(app.canStart, canStart)
            XCTAssertEqual(app.guidance.contains("Google Play"), !app.isFull)
        }
    }

    func testChecksTheSelectedDevice() async {
        let store = store()
        await store.check(nil, sdk: sdk)
        XCTAssertEqual(store.isInstalled, true)
        store.selectDevice("phone")
        await store.check(device(), sdk: sdk)
        XCTAssertEqual(store.app, backend.ready.androidAuto)
        XCTAssertEqual(backend.calls, [.status(nil), .status("phone")])
        // What another device had says nothing about this one.
        store.selectDevice("other")
        XCTAssertNil(store.app)
        XCTAssertEqual(store.isInstalled, true)
    }

    func testOnlyTheLatestCheckCounts() async {
        let store = store()
        store.selectDevice("one")
        backend.holds = true
        let check = Task { await store.check(device("one"), sdk: sdk) }
        await wait { backend.calls.count == 1 }
        XCTAssertTrue(store.isChecking)
        store.selectDevice("two")
        XCTAssertFalse(store.isChecking)
        backend.holds = false
        await check.value
        XCTAssertNil(store.app)
        XCTAssertFalse(store.isChecking)
    }

    func testACanceledCheckLeavesNothingBehind() async {
        let store = store()
        let check = Task { await store.check(nil, sdk: sdk) }
        check.cancel()
        await check.value
        XCTAssertFalse(store.isChecking)
        XCTAssertNil(store.isInstalled)
    }

    func testAMessageStaysUntilThePersonChecksAgain() async {
        let store = store()
        store.start(device: device(), sdk: nil)
        XCTAssertNil(store.activeSerial)
        XCTAssertEqual(store.message?.contains("Android SDK"), true)
        let first = store.message
        backend.status = .failure(.init(code: "ADB_FAILED", message: "ADB failed."))
        await store.check(nil, sdk: sdk, clearMessage: false)
        XCTAssertEqual(store.message, first)
        await store.check(nil, sdk: sdk)
        XCTAssertEqual(store.message, "ADB failed.")
        XCTAssertFalse(store.isChecking)
        await store.check(nil, sdk: nil)
        XCTAssertEqual(store.message, first)
        XCTAssertNil(store.isInstalled)
    }

    func testADeviceThatDoesNotAnswerSaysNothingAboutTheSDK() async {
        for installed in [true, false] {
            let store = store()
            backend.statusWithoutDevice = .success(.init(installed: installed))
            backend.status = .failure(.init(code: "ADB_FAILED", message: "ADB failed."))
            store.selectDevice("phone")
            await store.check(device(), sdk: sdk)
            XCTAssertEqual(store.isInstalled, installed)
            XCTAssertEqual(store.message, "ADB failed.")
            XCTAssertNil(store.app)
        }
        // Not even if nothing can be asked right after a download.
        let store = store()
        backend.statusWithoutDevice = .success(.init(installed: false))
        await store.check(device(), sdk: sdk)
        XCTAssertEqual(store.isInstalled, false)
        backend.statusWithoutDevice = backend.status
        store.installAcceptingLicenses(checking: nil, sdk: sdk, javaHome: "")
        await wait { store.message != nil }
        XCTAssertEqual(store.isInstalled, true)
    }

    func testOpensOnePageAtATime() async {
        let store = store()
        store.selectDevice("phone")
        backend.holds = true
        store.open(.store, on: device(), sdk: sdk)
        store.open(.store, on: device(), sdk: sdk)
        store.start(device: device(), sdk: sdk)
        XCTAssertNil(store.activeSerial)
        await wait { !backend.calls.isEmpty }
        backend.changes = [.failure(.init(code: "ADB_FAILED", message: "No page."))]
        // This is about a device that nobody looks at anymore.
        store.selectDevice("other")
        backend.holds = false
        await wait { !store.isOpening }
        XCTAssertEqual(backend.calls, [.open(.store, "phone", despiteLease: false)])
        XCTAssertNil(store.message)
    }

    func testQuittingDoesNotAskAboutAPage() async {
        let store = store()
        backend.holds = true
        backend.leaseRefusal = .init(code: "LEASE_HELD", message: "Leased.")
        store.open(.store, on: device(), sdk: sdk)
        await wait { !backend.calls.isEmpty }
        await store.stopAll()
        backend.holds = false
        await wait { !store.isOpening }
        XCTAssertTrue(questions.isEmpty)
    }

    func testInstallsAndThenChecks() async {
        let store = store()
        store.installAcceptingLicenses(checking: nil, sdk: sdk, javaHome: "/java")
        XCTAssertTrue(store.isInstalling)
        store.start(device: device(), sdk: sdk)
        XCTAssertNil(store.activeSerial, "It is not installed yet")
        await wait { store.isInstalled == true }
        XCTAssertEqual(backend.calls, [.install(java: "/java"), .status(nil)])
        XCTAssertFalse(store.isInstalling)

        backend.changes = [.failure(.init(code: "HEAD_UNIT_NOT_INSTALLED", message: "No network."))]
        store.installAcceptingLicenses(checking: nil, sdk: sdk, javaHome: "")
        await wait { !store.isInstalling }
        XCTAssertEqual(store.message, "No network.")
    }

    func testRunsUntilTheHeadUnitCloses() async {
        let store = store()
        store.start(device: device(), sdk: sdk)
        await wait { backend.isRunning }
        XCTAssertEqual(store.activeSerial, "phone")
        store.selectDevice("other")
        XCTAssertEqual(store.selectedSerial, "phone")
        store.start(device: device("other"), sdk: sdk)
        await store.check(device("other"), sdk: sdk)
        XCTAssertEqual(backend.calls, [.status("phone"), .run("phone", despiteLease: false)])
        backend.end = .success("A port is still open.")
        await wait { store.activeSerial == nil }
        XCTAssertTrue(store.connectionEnded)
        XCTAssertEqual(store.message?.hasPrefix("The Desktop Head Unit closed"), true)
        XCTAssertEqual(store.message?.hasSuffix("A port is still open."), true)
    }

    func testStopSaysOnlyWhatWasLeftBehind() async {
        for warning in [nil, "A port is still open."] {
            let store = store()
            backend.endWhenCanceled = .success(warning)
            store.start(device: device(), sdk: sdk)
            await wait { backend.isRunning }
            store.stop()
            await wait { store.activeSerial == nil }
            XCTAssertFalse(store.connectionEnded)
            XCTAssertEqual(store.message, warning)
        }
    }

    func testDoesNotStartWithoutWhatItNeeds() async {
        for (status, text) in [
            (Result<HeadUnitStatus, CommandLineToolError>.success(.init(installed: false, androidAuto: backend.ready.androidAuto)), "not installed"),
            (.success(.init(installed: true, androidAuto: .init(version: "1-stub", isStub: true))), "Google Play"),
            (.success(.init(installed: true, androidAuto: .init(version: "14", serverRunning: false))), "Start head unit server"),
            (.failure(.init(code: "NO_DEVICE", message: "No device is ready.")), "No device"),
        ] {
            let store = store()
            backend.calls = []
            backend.status = status
            store.start(device: device(), sdk: sdk)
            await wait { store.activeSerial == nil }
            XCTAssertEqual(store.message?.contains(text), true, text)
            XCTAssertFalse(store.connectionEnded)
            XCTAssertEqual(backend.calls, [.status("phone")])
        }
    }

    func testAFailureCountsAsAnEndedConnectionOnlyOnceItRan() async {
        for (starts, code) in [(false, "HEAD_UNIT_PROTECTION_MISSING"), (true, "HEAD_UNIT_FAILED")] {
            let store = store()
            backend.startsBeforeEnd = starts
            backend.end = .failure(.init(code: code, message: "It failed."))
            store.start(device: device(), sdk: sdk)
            await wait { store.activeSerial == nil }
            XCTAssertEqual(store.message, "It failed.")
            XCTAssertEqual(store.connectionEnded, starts)
        }
    }

    func testAsksBeforeItUsesSomebodyElsesDevice() async {
        backend.leaseRefusal = .init(code: "LEASE_HELD", message: "It is leased for tests.")
        for continuing in [true, false] {
            let store = store(continuing: continuing)
            questions = []
            backend.calls = []
            backend.end = .success(nil)
            store.start(device: device(), sdk: sdk)
            await wait { store.activeSerial == nil }
            XCTAssertEqual(questions, ["My phone: It is leased for tests."])
            XCTAssertEqual(
                backend.calls,
                [.status("phone"), .run("phone", despiteLease: false)] + (continuing ? [.run("phone", despiteLease: true)] : [])
            )
            XCTAssertEqual(store.message == nil, !continuing)

            backend.calls = []
            store.open(.settings, on: device(), sdk: sdk)
            await wait { backend.calls.count == (continuing ? 2 : 1) && questions.count == 2 }
            XCTAssertEqual(backend.calls.last, .open(.settings, "phone", despiteLease: continuing))
        }
    }

    func testQuittingEndsEverythingAndAsksNothing() async {
        let running = store()
        running.start(device: device(), sdk: sdk)
        await wait { backend.isRunning }
        backend.endWhenCanceled = .failure(.init(code: "LEASE_HELD", message: "Leased."))
        await running.stopAll()
        XCTAssertNil(running.activeSerial)
        backend.calls = []
        running.start(device: device(), sdk: sdk)
        running.installAcceptingLicenses(checking: nil, sdk: sdk, javaHome: "")
        XCTAssertNil(running.activeSerial)
        XCTAssertFalse(running.isInstalling)
        XCTAssertTrue(backend.calls.isEmpty)
    }
}

@MainActor
private final class FakeAndroidAuto: AndroidAutoRunning {
    enum Call: Equatable {
        case status(String?)
        case install(java: String)
        case open(AndroidAutoPage, String, despiteLease: Bool)
        case run(String, despiteLease: Bool)
    }

    let ready = HeadUnitStatus(installed: true, androidAuto: .init(version: "14", serverRunning: true))
    lazy var status: Result<HeadUnitStatus, CommandLineToolError> = .success(ready)
    var statusWithoutDevice: Result<HeadUnitStatus, CommandLineToolError>?
    var calls: [Call] = []
    var changes: [Result<Void, CommandLineToolError>] = []
    /// What anybody is told who does not insist.
    var leaseRefusal: CommandLineToolError?
    /// Keeps every status and page back.
    var holds = false
    var isRunning = false
    var startsBeforeEnd = true
    /// The head unit runs until there is one.
    var end: Result<String?, CommandLineToolError>?
    var endWhenCanceled: Result<String?, CommandLineToolError> = .success(nil)

    func headUnitStatus(device: AndroidDevice?, sdk: AndroidSDK) async -> Result<HeadUnitStatus, CommandLineToolError> {
        calls.append(.status(device?.serial))
        while holds { try? await Task.sleep(for: .milliseconds(1)) }
        return device == nil ? statusWithoutDevice ?? status : status
    }

    func installHeadUnitAcceptingLicenses(with tools: EmulatorToolchain) async -> Result<Void, CommandLineToolError> {
        calls.append(.install(java: tools.javaHome))
        return changes.isEmpty ? .success(()) : changes.removeFirst()
    }

    func open(
        _ page: AndroidAutoPage, on device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool
    ) async -> Result<Void, CommandLineToolError> {
        calls.append(.open(page, device.serial, despiteLease: despiteLease))
        while holds { try? await Task.sleep(for: .milliseconds(1)) }
        if let leaseRefusal, !despiteLease { return .failure(leaseRefusal) }
        return changes.isEmpty ? .success(()) : changes.removeFirst()
    }

    func runHeadUnit(
        device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool, onStarted: @escaping @MainActor @Sendable () -> Void
    ) async -> Result<String?, CommandLineToolError> {
        calls.append(.run(device.serial, despiteLease: despiteLease))
        if let leaseRefusal, !despiteLease { return .failure(leaseRefusal) }
        if startsBeforeEnd { onStarted() }
        isRunning = true
        defer { isRunning = false }
        while end == nil, !Task.isCancelled { try? await Task.sleep(for: .milliseconds(1)) }
        return Task.isCancelled ? endWhenCanceled : end ?? .success(nil)
    }
}
