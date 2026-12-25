import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class LogcatStoreTests: XCTestCase {
    func testFiltersEveryMinimumPriorityWithoutDiscardingEntries() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        let entries = LogcatPriority.allCases.enumerated().map { index, priority in
            entry(id: UInt64(index + 1), priority: priority)
        }

        store.updateDeviceAvailability(.usable(Self.device(), Self.sdk))
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.entries(entries))
        try await waitForEntryCount(store, expectedCount: entries.count)

        XCTAssertEqual(store.minimumPriority, .debug)
        XCTAssertEqual(store.visibleEntries.map(\.priority), [.debug, .info, .warn, .error, .assert])

        for minimumPriority in LogcatPriority.allCases {
            store.minimumPriority = minimumPriority
            XCTAssertEqual(
                store.visibleEntries.map(\.priority),
                LogcatPriority.allCases.filter { $0.severity >= minimumPriority.severity }
            )
        }

        store.minimumPriority = .info
        service.tell(.entries([entry(id: 7, priority: .debug)]))
        try await waitForEntryCount(store, expectedCount: 7)

        XCTAssertEqual(store.entries.count, 7)
        XCTAssertFalse(store.visibleEntries.contains(where: { $0.id == 7 }))
    }

    func testFilteringRebuildsVisibleRowsWithoutReenablingFollowMode() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        let entries = LogcatPriority.allCases.enumerated().map { index, priority in
            entry(id: UInt64(index + 1), priority: priority)
        }

        store.updateDeviceAvailability(.usable(Self.device(), Self.sdk))
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.entries(entries))
        try await waitForEntryCount(store, expectedCount: entries.count)
        store.userScrolledAwayFromLatest()
        let revisionBeforeFiltering = store.displayedEntryRevision

        store.minimumPriority = .error

        XCTAssertFalse(store.isFollowing)
        XCTAssertEqual(store.visibleEntries.map(\.priority), [.error, .assert])
        XCTAssertGreaterThan(store.displayedEntryRevision, revisionBeforeFiltering)
        store.stop()
    }

    func testSearchFiltersTagsAndMessagesWithoutRestartingTheStream() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        let entries = [
            LogcatEntry(
                id: 1,
                timestamp: .now,
                priority: .debug,
                processID: 101,
                threadID: 201,
                tag: "NetworkClient",
                message: "Request succeeded"
            ),
            LogcatEntry(
                id: 2,
                timestamp: .now,
                priority: .info,
                processID: 102,
                threadID: 202,
                tag: "Activity",
                message: "Loaded search result"
            ),
            LogcatEntry(
                id: 3,
                timestamp: .now,
                priority: .warn,
                processID: 103,
                threadID: 203,
                tag: "Database",
                message: "Retrying query"
            ),
        ]

        store.updateDeviceAvailability(.usable(Self.device(), Self.sdk))
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.entries(entries))
        try await waitForEntryCount(store, expectedCount: entries.count)

        store.searchText = "network"
        XCTAssertEqual(store.visibleEntries.map(\.id), [1])

        store.searchText = "SEARCH"
        XCTAssertEqual(store.visibleEntries.map(\.id), [2])

        store.searchText = "   "
        XCTAssertEqual(store.visibleEntries.map(\.id), [1, 2, 3])
        XCTAssertEqual(store.entries, entries)
        XCTAssertEqual(service.requests.count, 1)
        store.stop()
    }

    func testCrashAndExceptionFilterKeepsStackTracesAndExcludesRoutineErrorsWithoutRestartingTheStream() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        let entries = [
            LogcatEntry(
                id: 1,
                timestamp: .now,
                priority: .info,
                processID: 101,
                threadID: 201,
                tag: "Activity",
                message: "Resumed activity"
            ),
            LogcatEntry(
                id: 2,
                timestamp: .now,
                priority: .warn,
                processID: 101,
                threadID: 201,
                tag: "System.err",
                message: "java.lang.IllegalStateException: Unexpected state"
            ),
            LogcatEntry(
                id: 3,
                timestamp: .now,
                priority: .warn,
                processID: 101,
                threadID: 201,
                tag: "System.err",
                message: "at com.example.app.MainActivity.onCreate(MainActivity.kt:42)"
            ),
            LogcatEntry(
                id: 4,
                timestamp: .now,
                priority: .error,
                processID: 101,
                threadID: 201,
                tag: "AndroidRuntime",
                message: "FATAL EXCEPTION: main"
            ),
            LogcatEntry(
                id: 5,
                timestamp: .now,
                priority: .error,
                processID: 101,
                threadID: 201,
                tag: "AndroidRuntime",
                message: "at android.app.ActivityThread.main(ActivityThread.java:8000)"
            ),
            LogcatEntry(
                id: 6,
                timestamp: .now,
                priority: .debug,
                processID: 102,
                threadID: 202,
                tag: "ActivityManager",
                message: "ANR in com.example.app"
            ),
            LogcatEntry(
                id: 7,
                timestamp: .now,
                priority: .error,
                processID: 1062,
                threadID: 1062,
                tag: "libbinder.IPCThreadState",
                message: "binder thread pool (1 threads) starved for 104 ms"
            ),
            LogcatEntry(
                id: 8,
                timestamp: .now,
                priority: .error,
                processID: 1062,
                threadID: 2711,
                tag: "WifiHAL",
                message: "Creating message to get cached scan results"
            ),
            LogcatEntry(
                id: 9,
                timestamp: .now,
                priority: .info,
                processID: 1062,
                threadID: 2711,
                tag: "WifiHAL",
                message: "In GetCachedScanResultsCommand::handleResponse"
            ),
        ]

        store.updateDeviceAvailability(.usable(Self.device(), Self.sdk))
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.entries(entries))
        try await waitForEntryCount(store, expectedCount: entries.count)

        XCTAssertFalse(store.showsOnlyCrashesAndExceptions)
        store.showsOnlyCrashesAndExceptions = true

        XCTAssertEqual(store.visibleEntries.map(\.id), [2, 3, 4, 5, 6])
        XCTAssertEqual(store.entries, entries)
        XCTAssertEqual(service.requests.count, 1)
        store.stop()
    }

    func testCapsRetainedEntriesAtFiftyThousand() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        let entries = (1...50_600).map { entry(id: UInt64($0)) }

        store.updateDeviceAvailability(.usable(Self.device(), Self.sdk))
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.entries(entries))
        try await waitForEntryCount(store, expectedCount: LogcatStore.retentionLimit)

        XCTAssertEqual(store.entries.first?.id, 601)
        XCTAssertEqual(store.entries.last?.id, 50_600)
    }

    func testProcessesSustainedBatchesWithoutExceedingRetention() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        let batchSize = 250
        let batchCount = 240

        store.updateDeviceAvailability(.usable(Self.device(), Self.sdk))
        try await waitForCommands(service, expectedCount: 1)

        for batch in 0..<batchCount {
            let firstID = batch * batchSize + 1
            let entries = (firstID..<firstID + batchSize).map { entry(id: UInt64($0)) }
            service.tell(.entries(entries))
        }

        try await waitForLastEntryID(store, expectedID: UInt64(batchSize * batchCount))
        XCTAssertEqual(store.entries.count, LogcatStore.retentionLimit)
        XCTAssertEqual(store.visibleEntries.count, LogcatStore.retentionLimit)
        store.stop()
    }

    func testPauseFreezesDisplayedEntriesWhileIngestionContinuesAndRestoresFollowState() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)

        store.updateDeviceAvailability(.usable(Self.device(), Self.sdk))
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.entries([entry(id: 1)]))
        try await waitForEntryCount(store, expectedCount: 1)

        store.userScrolledAwayFromLatest()
        store.togglePause()
        XCTAssertTrue(store.isPaused)
        XCTAssertEqual(store.displayedStreamState, .paused)
        XCTAssertEqual(store.displayedEntries.map(\.id), [1])

        service.tell(.entries([entry(id: 2)]))
        try await waitForEntryCount(store, expectedCount: 2)
        XCTAssertEqual(store.displayedEntries.map(\.id), [1])

        store.togglePause()
        XCTAssertFalse(store.isPaused)
        XCTAssertFalse(store.isFollowing)
        XCTAssertEqual(store.displayedEntries.map(\.id), [1, 2])

        store.jumpToLatest()
        XCTAssertTrue(store.isFollowing)
        store.stop()
    }

    func testClearRemovesOnlyTheWindowEntries() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)

        store.updateDeviceAvailability(.usable(Self.device(), Self.sdk))
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.entries([entry(id: 1), entry(id: 2)]))
        try await waitForEntryCount(store, expectedCount: 2)
        store.togglePause()

        store.clear()

        XCTAssertEqual(store.entries, [])
        XCTAssertEqual(store.displayedEntries, [])
        XCTAssertEqual(service.requests.count, 1)
        store.stop()
    }

    func testPausedIngestionRemainsBounded() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        let initialEntries = (1...LogcatStore.retentionLimit).map { entry(id: UInt64($0)) }
        let laterEntries = (LogcatStore.retentionLimit + 1...LogcatStore.retentionLimit + 600).map {
            entry(id: UInt64($0))
        }

        store.updateDeviceAvailability(.usable(Self.device(), Self.sdk))
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.entries(initialEntries))
        try await waitForEntryCount(store, expectedCount: LogcatStore.retentionLimit)
        store.togglePause()
        service.tell(.entries(laterEntries))
        try await waitForLastEntryID(store, expectedID: 50_600)

        XCTAssertEqual(store.entries.first?.id, 601)
        XCTAssertEqual(store.entries.last?.id, 50_600)
        XCTAssertEqual(store.displayedEntries.first?.id, 1)
        XCTAssertEqual(store.displayedEntries.last?.id, 50_000)
        store.stop()
    }

    // MARK: The command

    func testFollowsOneDeviceWithOneCommand() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        store.updateDeviceAvailability(.unavailable)
        XCTAssertEqual(store.streamState, .disconnected)

        store.updateDeviceAvailability(Self.usable())
        XCTAssertEqual(store.streamState, .connecting)
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.connected(isInstalled: nil))
        XCTAssertEqual(store.streamState, .streaming)
        service.tell(.entries([entry(id: 1)]))

        // It does all of this by itself.
        service.tell(.disconnected)
        store.updateDeviceAvailability(.unavailable)
        XCTAssertEqual(store.streamState, .disconnected)
        store.updateDeviceAvailability(Self.usable("2"))
        XCTAssertEqual(store.streamState, .disconnected)
        service.tell(.connected(isInstalled: nil))
        service.tell(.entries([entry(id: 2)]))

        XCTAssertEqual(store.streamState, .streaming)
        XCTAssertEqual(store.entries.map(\.message), ["Message 1", "Message 2"])
        XCTAssertEqual(service.requests, [.init(transportID: "1", package: nil)])
        XCTAssertEqual(service.canceled, 0)

        store.stop()
        try await wait("the end of the command") { service.canceled == 1 }
        service.tell(.entries([entry(id: 3)]))
        store.updateDeviceAvailability(Self.usable("3"))
        XCTAssertEqual(store.entries.count, 2)
        XCTAssertEqual(store.streamState, .stopped)
        XCTAssertEqual(service.requests.count, 1)
    }

    func testStartsAgainAfterAFailureAndThenReplacesTheEntries() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service, retryDelay: .milliseconds(300))
        defer { store.stop() }
        store.updateDeviceAvailability(Self.usable())
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.connected(isInstalled: nil))
        service.tell(.entries([entry(id: 1)]))

        service.fail("LOGCAT_FAILED")
        try await wait("the failure") { store.streamState == .failed("It failed.") }
        // A change of what is known about the device does not make it faster.
        store.updateDeviceAvailability(.usable(Self.device(avd: "Pixel_9"), Self.sdk))
        XCTAssertEqual(service.requests.count, 1)
        XCTAssertEqual(store.entries.count, 1)

        try await waitForCommands(service, expectedCount: 2)
        XCTAssertEqual(store.entries.count, 1)
        service.tell(.connected(isInstalled: nil))
        service.tell(.entries([entry(id: 1), entry(id: 2)]))
        XCTAssertEqual(store.entries.map(\.message), ["Message 1", "Message 2"])
    }

    func testADeviceThatLeavesAfterAFailureIsFollowedOnceItIsBack() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service, retryDelay: .seconds(1))
        defer { store.stop() }
        store.updateDeviceAvailability(Self.usable())
        try await waitForCommands(service, expectedCount: 1)
        service.fail("LOGCAT_FAILED")
        try await wait("the failure") { store.streamState == .failed("It failed.") }

        store.updateDeviceAvailability(.unavailable)
        try await Task.sleep(for: .milliseconds(1200))
        XCTAssertEqual(service.requests.count, 1)
        XCTAssertEqual(store.streamState, .disconnected)

        store.updateDeviceAvailability(Self.usable())
        try await waitForCommands(service, expectedCount: 2)
    }

    func testClosingTheWindowEndsTheWaitAfterAFailure() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service, retryDelay: .seconds(1))
        store.updateDeviceAvailability(Self.usable())
        try await waitForCommands(service, expectedCount: 1)
        service.fail("LOGCAT_FAILED")
        try await wait("the failure") { store.streamState == .failed("It failed.") }
        store.stop()
        try await Task.sleep(for: .milliseconds(1200))
        XCTAssertEqual(service.requests.count, 1)
        XCTAssertEqual(store.streamState, .stopped)
    }

    func testAReplacedDeviceIsLeftAloneUntilThereIsANewConnection() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service, retryDelay: .milliseconds(20))
        defer { store.stop() }
        store.updateDeviceAvailability(Self.usable())
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.connected(isInstalled: nil))
        service.tell(.entries([entry(id: 1)]))
        service.fail("DEVICE_REPLACED")
        try await wait("the failure") { store.streamState == .replaced }
        store.updateDeviceAvailability(Self.usable())
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(service.requests.count, 1)
        XCTAssertEqual(store.entries.count, 1)

        store.updateDeviceAvailability(Self.usable("2"))
        try await waitForCommands(service, expectedCount: 2)
        // The app knew the next connection before the command had failed.
        store.updateDeviceAvailability(Self.usable("3"))
        service.fail("DEVICE_REPLACED")
        try await waitForCommands(service, expectedCount: 3)
        XCTAssertEqual(service.requests.map(\.transportID), ["1", "2", "3"])
    }

    func testAnotherEmulatorWithTheSerialEndsTheCommand() async throws {
        let window = LogcatWindowID(serial: "emulator-5554", avd: "Pixel_9")
        func availability(_ devices: [AndroidDevice]) -> LogcatDeviceAvailability {
            LogcatDeviceAvailability(window, among: devices, sdk: Self.sdk)
        }
        XCTAssertEqual(availability([]), .unavailable)
        XCTAssertEqual(LogcatDeviceAvailability(window, among: [Self.device()], sdk: nil), .unavailable)
        // Nobody knows yet whether it is another one.
        XCTAssertEqual(availability([Self.device()]), .unavailable)
        let own = availability([Self.device(avd: "Pixel_9")])
        XCTAssertEqual(own, .usable(Self.device(avd: "Pixel_9"), Self.sdk))
        let other = availability([Self.device(avd: "Tablet")])
        XCTAssertEqual(other, .replaced)

        let service = LogcatStandIn()
        let store = makeStore(service: service)
        defer { store.stop() }
        store.updateDeviceAvailability(own)
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.connected(isInstalled: nil))
        service.tell(.entries([entry(id: 1)]))
        store.updateDeviceAvailability(other)
        try await wait("the end of the command") { service.canceled == 1 }
        XCTAssertEqual(store.streamState, .replaced)
        XCTAssertEqual(store.entries.count, 1)

        store.updateDeviceAvailability(own)
        try await waitForCommands(service, expectedCount: 2)
        service.tell(.connected(isInstalled: nil))
        XCTAssertEqual(store.entries, [])
    }

    func testChoosingAnAppStartsAnotherCommandWithoutOldEntries() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        defer { store.stop() }
        store.updateDeviceAvailability(Self.usable())
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.connected(isInstalled: nil))
        service.tell(.entries([entry(id: 1, applicationID: "com.b"), entry(id: 2, applicationID: "com.a"), entry(id: 3)]))
        XCTAssertEqual(store.loggedApplicationIDs, ["com.a", "com.b"])

        store.selectApplicationID(" com.a ")
        XCTAssertEqual(store.entries, [])
        try await waitForCommands(service, expectedCount: 2)
        // The old command had this ready.
        service.listeners[0](.entries([entry(id: 4)]))
        XCTAssertEqual(store.entries, [])
        service.tell(.connected(isInstalled: true))
        XCTAssertEqual(store.streamState, .waitingForApplication("com.a", isInstalled: true))
        service.tell(.entries([LogcatEntry(gap: "Missing")]))
        XCTAssertEqual(store.streamState, .waitingForApplication("com.a", isInstalled: true))
        service.tell(.entries([entry(id: 5, applicationID: "com.a")]))
        XCTAssertEqual(store.streamState, .streaming)
        XCTAssertEqual(store.loggedApplicationIDs, ["com.a", "com.b"])

        store.selectApplicationID("com.a")
        store.selectApplicationID("com.none")
        try await waitForCommands(service, expectedCount: 3)
        service.tell(.connected(isInstalled: false))
        XCTAssertEqual(store.streamState, .waitingForApplication("com.none", isInstalled: false))

        // While the device is away, the old command would go on with the old app.
        service.tell(.disconnected)
        store.updateDeviceAvailability(.unavailable)
        store.selectApplicationID("")
        XCTAssertEqual(store.streamState, .disconnected)
        store.updateDeviceAvailability(Self.usable("2"))
        try await waitForCommands(service, expectedCount: 4)
        XCTAssertEqual(service.requests.map(\.package), [nil, "com.a", "com.none", nil])
        try await wait("the end of the others") { service.canceled == 3 }
    }

    func testEveryFilterLeavesTheGaps() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        defer { store.stop() }
        store.updateDeviceAvailability(Self.usable())
        try await waitForCommands(service, expectedCount: 1)
        service.tell(.entries([entry(id: 1), LogcatEntry(gap: "3 entries are missing here."), entry(id: 3)]))
        store.minimumPriority = .assert
        store.searchText = "nothing"
        store.showsOnlyCrashesAndExceptions = true
        XCTAssertEqual(store.displayedEntries.map(\.message), ["3 entries are missing here."])
        XCTAssertEqual(store.displayedEntries.map(\.id), [2])
    }

    func testRemovesOldEntriesFromAFilteredList() async throws {
        let service = LogcatStandIn()
        let store = makeStore(service: service)
        defer { store.stop() }
        store.updateDeviceAvailability(Self.usable())
        try await waitForCommands(service, expectedCount: 1)
        store.minimumPriority = .error
        service.tell(.entries((1...LogcatStore.retentionLimit).map { entry(id: UInt64($0), priority: $0 % 400 == 0 ? .error : .debug) }))
        let revision = store.displayedEntryRevision
        service.tell(.entries([entry(id: 0)]))
        XCTAssertEqual(store.entries.count, LogcatStore.retentionLimit - 499)
        XCTAssertEqual(store.displayedEntries.first?.id, 800)
        XCTAssertEqual(store.displayedEntries, store.entries.filter { $0.priority == .error })
        XCTAssertGreaterThan(store.displayedEntryRevision, revision)
    }

    private func entry(
        id: UInt64,
        priority: LogcatPriority = .debug,
        applicationID: String? = nil
    ) -> LogcatEntry {
        LogcatEntry(
            id: id,
            timestamp: Date(timeIntervalSince1970: TimeInterval(id)),
            priority: priority,
            processID: 101,
            threadID: 201,
            applicationID: applicationID,
            tag: "Tag",
            message: "Message \(id)"
        )
    }

    private static let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/platform-tools/adb", source: .androidHome)

    private static func device(_ transportID: String = "1", avd: String? = nil) -> AndroidDevice {
        AndroidDevice(
            serial: "emulator-5554", displayName: "Pixel", connectionState: .connected, kind: .emulator, model: nil,
            product: nil, deviceCodeName: nil, transportID: transportID, avd: avd.map { RunningAVD(name: $0, path: $0) }
        )
    }

    private static func usable(_ transportID: String = "1") -> LogcatDeviceAvailability {
        .usable(device(transportID), sdk)
    }

    private func makeStore(service: LogcatStandIn, retryDelay: Duration = .seconds(60)) -> LogcatStore {
        LogcatStore(source: service, retryDelay: retryDelay)
    }

    private func waitForCommands(_ service: LogcatStandIn, expectedCount: Int) async throws {
        try await wait("\(expectedCount) commands") { service.requests.count == expectedCount }
    }

    private func waitForEntryCount(_ store: LogcatStore, expectedCount: Int) async throws {
        try await wait("\(expectedCount) entries") { store.entries.count == expectedCount }
    }

    private func waitForLastEntryID(_ store: LogcatStore, expectedID: UInt64) async throws {
        try await wait("entry \(expectedID)") { store.entries.last?.id == expectedID }
    }

    private func wait(_ what: String, until isTrue: () -> Bool) async throws {
        for _ in 0..<500 {
            if isTrue() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("Expected \(what)")
    }
}

/// Takes the place of the command. The last one that was started is the one that speaks.
@MainActor
private final class LogcatStandIn: LogcatFollowing {
    struct Request: Equatable {
        let transportID: String?
        let package: String?
    }

    private(set) var requests: [Request] = []
    private(set) var canceled = 0
    private(set) var listeners: [@MainActor @Sendable (LogcatEvent) -> Void] = []
    private var ends: [AsyncStream<CommandLineToolError>.Continuation] = []

    func followLogcat(
        of device: AndroidDevice, sdk: AndroidSDK, package: String?,
        onEvent: @escaping @MainActor @Sendable (LogcatEvent) -> Void
    ) async -> CommandLineToolError {
        let (failures, end) = AsyncStream.makeStream(of: CommandLineToolError.self)
        requests.append(.init(transportID: device.transportID, package: package))
        listeners.append(onEvent)
        ends.append(end)
        for await failure in failures { return failure }
        canceled += 1
        return .logcatStopped
    }

    func tell(_ event: LogcatEvent) {
        listeners.last?(event)
    }

    func fail(_ code: String) {
        ends.last?.yield(.init(code: code, message: "It failed."))
    }
}
