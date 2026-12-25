import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class DesktopHeadUnitTests: XCTestCase {
    private lazy var backend = FakeAndroidAuto()
    private let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/adb", source: .standardLocation)
    private var questions: [String] = []

    /// The first device is selected.
    private func store(continuing: Bool? = nil, connected: [String] = ["phone", "other"]) -> DesktopHeadUnitStore {
        let store = DesktopHeadUnitStore(backend: backend, leaseQuestion: LeaseQuestion { [unowned self] name, reason in
            questions.append("\(name): \(reason)")
            if continuing == nil { XCTFail("Nobody should be asked") }
            return continuing ?? false
        })
        store.use(connected.map { device($0) })
        return store
    }

    private func device(
        _ serial: String = "phone", kind: AndroidDeviceKind = .physical, transportID: String = "1"
    ) -> AndroidDevice {
        AndroidDevice(serial: serial, displayName: "My \(serial)", connectionState: .connected, kind: kind,
                      model: nil, product: nil, deviceCodeName: nil, transportID: transportID)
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
        let store = store(connected: [])
        await store.check(sdk: sdk)
        XCTAssertEqual(store.isInstalled, true)
        store.use([device("phone"), device("other")])
        await store.check(sdk: sdk)
        XCTAssertEqual(store.app, backend.ready.androidAuto)
        XCTAssertEqual(backend.calls, [.status(nil), .status("phone")])
        // What another device had says nothing about this one.
        store.selectDevice(device("other"))
        XCTAssertNil(store.app)
        XCTAssertEqual(store.isInstalled, true)
    }

    func testNoOtherDeviceTakesThePlaceOfOneThatLeft() async {
        let emulator = device("emulator-5554", kind: .emulator, transportID: "3")
        let store = store(connected: [])
        store.use([emulator, device("other")])
        XCTAssertEqual(store.device, emulator)
        await store.check(sdk: sdk)
        backend.calls = []
        backend.statusWithoutDevice = .success(.init(installed: true))

        // The next emulator has the serial of the one before.
        store.use([device("emulator-5554", kind: .emulator, transportID: "4"), device("other")])
        XCTAssertNil(store.device)
        XCTAssertEqual(store.selected, emulator, "To say what is missing")
        store.start(sdk: sdk)
        store.open(.settings, sdk: sdk)
        XCTAssertNil(store.activeSerial)
        XCTAssertFalse(store.isOpening)
        await store.check(sdk: sdk)
        XCTAssertNil(store.app)
        XCTAssertEqual(store.isInstalled, true)
        XCTAssertEqual(backend.calls, [.status(nil)])
    }

    func testAPhoneThatIsPluggedInAgainIsStillSelected() async {
        let store = store()
        store.use([device("other")])
        XCTAssertNil(store.device)
        store.use([device("other"), device("phone", transportID: "9")])
        XCTAssertEqual(store.device?.id, device("phone", transportID: "9").id)
        store.selectDevice(nil)
        store.use([device("other")])
        store.use([])
        store.use([device("other")])
        XCTAssertNil(store.selected, "The person chose none")
    }

    func testOpeningThePhoneThatCameBackKeepsWhatIsKnown() async {
        let store = store()
        let again = device("phone", transportID: "9")
        store.use([again])
        await store.check(sdk: sdk)
        store.selectDevice(again)
        XCTAssertEqual(store.selected, again)
        XCTAssertNotNil(store.app)
    }

    func testACheckThatWorksTakesAwayTheProblemOfTheOneBefore() async {
        let store = store()
        let works = backend.status
        backend.status = .failure(.init(message: "ADB failed."))
        await store.check(sdk: sdk, clearMessage: false)
        XCTAssertEqual(store.message, "ADB failed.")
        backend.status = works
        await store.check(sdk: sdk, clearMessage: false)
        XCTAssertNil(store.message)

        // How a session ended stays.
        backend.end = .success(nil)
        store.start(sdk: sdk)
        await wait { store.activeSerial == nil }
        let ended = store.message
        await store.check(sdk: sdk, clearMessage: false)
        XCTAssertNotNil(ended)
        XCTAssertEqual(store.message, ended)
    }

    func testAPhoneThatLeftDuringItsSessionIsMissingAfterIt() async {
        let store = store()
        store.start(sdk: sdk)
        await wait { backend.isRunning }
        store.use([device("other")])
        backend.statusWithoutDevice = .success(.init(installed: true))
        backend.end = .success(nil)
        await wait { store.activeSerial == nil }
        XCTAssertTrue(store.connectionEnded)
        await store.check(sdk: sdk)
        XCTAssertNil(store.device)
        XCTAssertNil(store.app)
        XCTAssertEqual(store.selected?.serial, "phone")
        XCTAssertEqual(backend.calls.last, .status(nil))
    }

    func testOnlyTheLatestCheckCounts() async {
        let store = store(connected: ["one", "two"])
        backend.holds = true
        let check = Task { await store.check(sdk: sdk) }
        await wait { backend.calls.count == 1 }
        XCTAssertTrue(store.isChecking)
        store.selectDevice(device("two"))
        XCTAssertFalse(store.isChecking)
        backend.holds = false
        await check.value
        XCTAssertNil(store.app)
        XCTAssertFalse(store.isChecking)
    }

    func testACanceledCheckLeavesNothingBehind() async {
        let store = store(connected: [])
        let check = Task { await store.check(sdk: sdk) }
        check.cancel()
        await check.value
        XCTAssertFalse(store.isChecking)
        XCTAssertNil(store.isInstalled)
    }

    func testAMessageStaysUntilThePersonChecksAgain() async {
        let store = store()
        store.start(sdk: nil)
        XCTAssertNil(store.activeSerial)
        XCTAssertEqual(store.message?.contains("Android SDK"), true)
        let first = store.message
        backend.status = .failure(.init(code: "ADB_FAILED", message: "ADB failed."))
        await store.check(sdk: sdk, clearMessage: false)
        XCTAssertEqual(store.message, first)
        await store.check(sdk: sdk)
        XCTAssertEqual(store.message, "ADB failed.")
        XCTAssertFalse(store.isChecking)
        await store.check(sdk: nil)
        XCTAssertEqual(store.message, first)
        XCTAssertNil(store.isInstalled)
    }

    func testADeviceThatDoesNotAnswerSaysNothingAboutTheSDK() async {
        for installed in [true, false] {
            let store = store()
            backend.statusWithoutDevice = .success(.init(installed: installed))
            backend.status = .failure(.init(code: "ADB_FAILED", message: "ADB failed."))
            store.selectDevice(device("phone"))
            await store.check(sdk: sdk)
            XCTAssertEqual(store.isInstalled, installed)
            XCTAssertEqual(store.message, "ADB failed.")
            XCTAssertNil(store.app)
        }
        // Not even if nothing can be asked right after a download.
        let store = store()
        backend.statusWithoutDevice = .success(.init(installed: false))
        await store.check(sdk: sdk)
        XCTAssertEqual(store.isInstalled, false)
        backend.statusWithoutDevice = backend.status
        store.use([])
        store.installAcceptingLicenses(sdk: sdk, javaHome: "")
        await wait { store.message != nil }
        XCTAssertEqual(store.isInstalled, true)
    }

    func testOpensOnePageAtATime() async {
        let store = store()
        store.selectDevice(device("phone"))
        backend.holds = true
        store.open(.store, sdk: sdk)
        store.open(.store, sdk: sdk)
        store.start(sdk: sdk)
        XCTAssertNil(store.activeSerial)
        await wait { !backend.calls.isEmpty }
        backend.changes = [.failure(.init(code: "ADB_FAILED", message: "No page."))]
        // This is about a device that nobody looks at anymore.
        store.selectDevice(device("other"))
        backend.holds = false
        await wait { !store.isOpening }
        XCTAssertEqual(backend.calls, [.open(.store, "phone", despiteLease: false)])
        XCTAssertNil(store.message)
    }

    func testQuittingDoesNotAskAboutAPage() async {
        let store = store()
        backend.holds = true
        backend.leaseRefusal = .init(code: "LEASE_HELD", message: "Leased.")
        store.open(.store, sdk: sdk)
        await wait { !backend.calls.isEmpty }
        await store.stopAll()
        backend.holds = false
        await wait { !store.isOpening }
        XCTAssertTrue(questions.isEmpty)
    }

    func testInstallsAndThenChecks() async {
        let store = store(connected: [])
        store.installAcceptingLicenses(sdk: sdk, javaHome: "/java")
        XCTAssertTrue(store.isInstalling)
        // The phone came during the download.
        store.use([device()])
        store.start(sdk: sdk)
        XCTAssertNil(store.activeSerial, "It is not installed yet")
        await wait { store.isInstalled == true }
        XCTAssertEqual(backend.calls, [.install(java: "/java"), .status("phone")])
        XCTAssertFalse(store.isInstalling)

        backend.changes = [.failure(.init(code: "HEAD_UNIT_NOT_INSTALLED", message: "No network."))]
        store.installAcceptingLicenses(sdk: sdk, javaHome: "")
        await wait { !store.isInstalling }
        XCTAssertEqual(store.message, "No network.")
    }

    func testRunsUntilTheHeadUnitCloses() async {
        let store = store()
        store.start(sdk: sdk)
        await wait { backend.isRunning }
        XCTAssertEqual(store.activeSerial, "phone")
        store.selectDevice(device("other"))
        XCTAssertEqual(store.selected?.serial, "phone")
        store.start(sdk: sdk)
        await store.check(sdk: sdk)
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
            store.start(sdk: sdk)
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
            store.start(sdk: sdk)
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
            store.start(sdk: sdk)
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
            store.start(sdk: sdk)
            await wait { store.activeSerial == nil }
            XCTAssertEqual(questions, ["My phone: It is leased for tests."])
            XCTAssertEqual(
                backend.calls,
                [.status("phone"), .run("phone", despiteLease: false)] + (continuing ? [.run("phone", despiteLease: true)] : [])
            )
            XCTAssertEqual(store.message == nil, !continuing)

            backend.calls = []
            store.open(.settings, sdk: sdk)
            await wait { backend.calls.count == (continuing ? 2 : 1) && questions.count == 2 }
            XCTAssertEqual(backend.calls.last, .open(.settings, "phone", despiteLease: continuing))
        }
    }

    func testQuittingEndsEverythingAndAsksNothing() async {
        let running = store()
        running.start(sdk: sdk)
        await wait { backend.isRunning }
        backend.endWhenCanceled = .failure(.init(code: "LEASE_HELD", message: "Leased."))
        await running.stopAll()
        XCTAssertNil(running.activeSerial)
        backend.calls = []
        running.start(sdk: sdk)
        running.installAcceptingLicenses(sdk: sdk, javaHome: "")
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
