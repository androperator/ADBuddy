import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class DroidSimStoreTests: XCTestCase {
    private let droidSim = TestDroidSim()
    private lazy var store = DroidSimStore(droidSim: droidSim)
    private let archive = AndroidPackageArchive(fileURL: URL(fileURLWithPath: "/tmp/My App.apk"))
    private let crash = CommandLineToolError(code: "DROIDSIM_FAILED", message: "The app crashed.")

    func testOffersWhatThisMacHas() async {
        await store.refreshAvailability()
        XCTAssertFalse(store.isAvailable)
        droidSim.isAvailable = true
        await store.refreshAvailability()
        XCTAssertTrue(store.isAvailable)

        await store.loadProfiles()
        XCTAssertEqual(store.profiles, ["phone"])
        droidSim.profiles = .success(["phone", "mine"])
        await store.loadProfiles()
        droidSim.profiles = .success([])
        await store.loadProfiles()
        XCTAssertEqual(store.profiles, ["phone", "mine"])
    }

    func testAWindowIsFollowedUntilItsAppFails() async throws {
        store.open(archive, profile: "phone", sdk: nil)
        try await wait { self.droidSim.windows.count == 1 }
        XCTAssertEqual(store.opening?.state, .opening)
        store.open(archive, profile: "tablet", sdk: nil)
        XCTAssertEqual(store.opening?.profile, "phone", "One at a time")

        droidSim.windows[0].tell(.opened(instance: "one"))
        XCTAssertEqual(store.opening?.state, .opened)
        XCTAssertEqual(store.feedback, .openRequested("My App.apk"))
        XCTAssertFalse(store.isOpening)

        let unlisted = CommandLineToolError(message: "Port taken.")
        droidSim.windows[0].tell(.unlisted(unlisted))
        XCTAssertEqual(store.feedback, .notListed(unlisted))
        XCTAssertEqual(store.opening?.state, .opened)
        droidSim.windows[0].tell(.leftover(unlisted))
        XCTAssertEqual(store.feedback, .notStopped(unlisted))

        droidSim.windows[0].end(.failure(crash))
        try await wait { self.store.feedback == .notOpened(self.crash) }
        XCTAssertEqual(store.opening?.state, .failed("The app crashed."))
    }

    func testAnAppThatWasNotOpenedCanBeTriedAgain() async throws {
        let isOpen = CommandLineToolError(code: "DROIDSIM_ALREADY_OPEN", message: "It is open.")
        store.open(archive, profile: "phone", sdk: nil)
        try await wait { self.droidSim.windows.count == 1 }
        droidSim.windows[0].end(.failure(isOpen))
        try await wait { !self.store.isOpening && self.store.feedback != nil }
        XCTAssertEqual(store.feedback?.title, "App Is Already Open in DroidSim")
        XCTAssertEqual(store.opening?.state, .failed("It is open."))

        store.open(archive, profile: "phone", sdk: nil)
        try await wait { self.droidSim.windows.count == 2 }
        XCTAssertNil(store.feedback)
    }

    func testAnEarlierWindowDoesNotChangeTheSheetOfALaterOne() async throws {
        store.open(archive, profile: "phone", sdk: nil)
        try await wait { self.droidSim.windows.count == 1 }
        droidSim.windows[0].tell(.opened(instance: "one"))
        store.open(archive, profile: "tablet", sdk: nil)
        try await wait { self.droidSim.windows.count == 2 }

        droidSim.windows[0].end(.failure(crash))
        try await wait { self.store.feedback == .notOpened(self.crash) }
        XCTAssertEqual(store.opening?.profile, "tablet")
        XCTAssertEqual(store.opening?.state, .opening)
        XCTAssertTrue(store.isOpening)
    }

    func testAClosedWindowSaysNothing() async throws {
        store.open(archive, profile: "phone", sdk: nil)
        try await wait { self.droidSim.windows.count == 1 }
        droidSim.windows[0].tell(.opened(instance: "one"))
        let feedback = store.feedback
        droidSim.windows[0].end(.success(()))
        try await wait { self.droidSim.windows[0].hasReturned }
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(store.feedback, feedback)
        XCTAssertEqual(store.opening?.state, .opened)
    }

    func testStoppingAWindowIsNoFailureOfItsApp() async throws {
        store.open(archive, profile: "phone", sdk: nil)
        try await wait { self.droidSim.windows.count == 1 }
        droidSim.windows[0].tell(.opened(instance: "one"))
        let device = window("one")
        XCTAssertTrue(store.canStop(device))

        droidSim.isHeld = true
        let stopping = Task { await store.stop(device) }
        try await wait { self.droidSim.stopped == ["one"] }
        XCTAssertFalse(store.canStop(device))
        await store.stop(device)
        XCTAssertEqual(droidSim.stopped, ["one"], "Only once")
        droidSim.windows[0].tell(.unlisted(crash))
        droidSim.isHeld = false
        await stopping.value
        XCTAssertEqual(store.feedback, .stopped("one"))

        droidSim.windows[0].end(.failure(crash))
        try await wait { self.droidSim.windows[0].hasReturned }
        for _ in 0..<20 { await Task.yield() }
        XCTAssertEqual(store.feedback, .stopped("one"))
        XCTAssertTrue(store.canStop(device))
    }

    func testAFailedStopIsToldAndTheWindowIsStillFollowed() async throws {
        store.open(archive, profile: "phone", sdk: nil)
        try await wait { self.droidSim.windows.count == 1 }
        droidSim.windows[0].tell(.opened(instance: "one"))
        let refused = CommandLineToolError(message: "It is still open.")
        droidSim.stopResult = .failure(refused)
        await store.stop(window("one"))
        XCTAssertEqual(store.feedback, .notStopped(refused))

        droidSim.windows[0].end(.failure(crash))
        try await wait { self.store.feedback == .notOpened(self.crash) }
    }

    func testAWindowWithoutANameCannotBeStopped() async {
        XCTAssertFalse(store.canStop(window(nil)))
        await store.stop(window(nil))
        XCTAssertEqual(droidSim.stopped, [])
    }

    private func window(_ instance: String?) -> AndroidDevice {
        AndroidDevice(
            serial: "emulator-5584", displayName: instance ?? "unit", connectionState: .connected, kind: .droidSim,
            model: nil, product: nil, deviceCodeName: nil, transportID: "7", droidSimInstance: instance
        )
    }

    private func wait(until isTrue: () -> Bool) async throws {
        for _ in 0..<2_000 where !isTrue() { try await Task.sleep(for: .milliseconds(5)) }
        XCTAssertTrue(isTrue())
    }
}

/// Opens nothing. The test says what happens to each window.
@MainActor
private final class TestDroidSim: DroidSimRunning {
    final class Window {
        let tell: @MainActor @Sendable (DroidSimEvent) -> Void
        fileprivate var result: Result<Void, CommandLineToolError>?
        fileprivate(set) var hasReturned = false

        init(tell: @escaping @MainActor @Sendable (DroidSimEvent) -> Void) { self.tell = tell }

        func end(_ result: Result<Void, CommandLineToolError>) { self.result = result }
    }

    var isAvailable = false
    var profiles: Result<[String], CommandLineToolError> = .failure(.init(message: "No profiles."))
    var stopResult: Result<Void, CommandLineToolError> = .success(())
    /// Whether stopping has to wait.
    var isHeld = false
    private(set) var windows: [Window] = []
    private(set) var stopped: [String] = []

    func isDroidSimAvailable() async -> Bool { isAvailable }

    func droidSimProfiles() async -> Result<[String], CommandLineToolError> { profiles }

    func openInDroidSim(
        _ archive: AndroidPackageArchive, profile: String, sdk: AndroidSDK?,
        onEvent: @escaping @MainActor @Sendable (DroidSimEvent) -> Void
    ) async -> Result<Void, CommandLineToolError> {
        let window = Window(tell: onEvent)
        windows.append(window)
        while window.result == nil {
            // A test that has ended does not wait for its windows.
            guard (try? await Task.sleep(for: .milliseconds(1))) != nil else { return .success(()) }
        }
        window.hasReturned = true
        return window.result ?? .success(())
    }

    func stopDroidSim(instance: String) async -> Result<Void, CommandLineToolError> {
        stopped.append(instance)
        while isHeld { try? await Task.sleep(for: .milliseconds(1)) }
        return stopResult
    }
}
