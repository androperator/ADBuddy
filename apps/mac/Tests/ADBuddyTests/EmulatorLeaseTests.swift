@preconcurrency import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore
@testable import ADBuddyMCP

/// Every test uses a temporary lease folder and a fake helper; none reads this Mac's real leases.
@MainActor
final class EmulatorLeaseTests: XCTestCase {
    private var root: URL!
    private var stock: AndroidSDK!
    private var customized: AndroidSDK!

    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root.appendingPathComponent("devices/leases"), withIntermediateDirectories: true)
        try Data().write(to: root.appendingPathComponent("devices/fleet.lock"))
        for name in ["stock", "custom"] {
            let emulator = root.appendingPathComponent("\(name)/emulator/emulator")
            try FileManager.default.createDirectory(at: emulator.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data().write(to: emulator)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: emulator.path)
        }
        stock = AndroidSDK(rootPath: root.appendingPathComponent("stock").path, adbPath: "/adb", source: .androidHome)
        customized = AndroidSDK(rootPath: root.appendingPathComponent("custom").path, adbPath: "/adb", source: .androidHome)
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: root) }

    func testStartAndStopGoOnlyThroughTheHelper() async throws {
        let helper = FakeHelper { arguments, _ in
            arguments.first == "start"
                ? ok(#"{"avdName":"Pixel","serial":"emulator-5554","booted":true,"started":true}"#)
                : ok(#"{"avdName":"Pixel","serial":"emulator-5554","stopped":true}"#)
        }
        let tools = RecordingTools()
        let store = makeStore(helper, tools)
        store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        try await wait { helper.commands.count == 1 }
        store.updateRunningStatus(using: [emulator()], sdk: stock)
        try await wait { store.virtualDevices.first?.status.runningDevice != nil }
        store.stop(store.virtualDevices[0])
        try await wait { store.feedback == .stopRequested(store.virtualDevices[0]) || helper.commands.count == 2 }

        XCTAssertEqual(helper.commands, [["start", "Pixel", "--mode", "quick"], ["stop", "--serial", "emulator-5554"]])
        XCTAssertEqual(tools.launches, [])
        XCTAssertFalse(tools.commands.contains { $0.contains("kill") })
    }

    func testModesAndCustomizedEmulatorReachTheHelper() async throws {
        let helper = FakeHelper { _, _ in ok(#"{"avdName":"Pixel","serial":"emulator-5554","booted":true,"started":false}"#) }
        for (mode, argument, path) in [
            (AndroidEmulatorStartMode.coldBoot, "cold", customized.rootPath), (.wipeData, "wipe", stock.rootPath),
        ] {
            let store = makeStore(helper, RecordingTools(), appearance: customized)
            store.registerCreatedVirtualDevice(name: "Pixel")
            store.start(store.virtualDevices[0], mode: mode)
            try await wait { helper.commands.last == ["start", "Pixel", "--mode", argument] }
            // The emulator already ran, so the helper left it alone. That must not look like a wipe.
            try await wait { store.feedback?.isSuccess == false }
            XCTAssertTrue(store.feedback?.detail.contains(mode == .wipeData ? "its data was not wiped" : "not cold booted") == true)
            XCTAssertEqual(helper.emulatorPaths.last, "\(path)/emulator/emulator")
        }
    }

    func testARefusalSaysWhoHoldsTheEmulatorAndLeavesItStopped() async throws {
        let helper = FakeHelper { _, _ in failed(
            "LEASE_HELD", #"{"avd":"Pixel","holder":{"lease":"00000001","owner":{"label":"agent"},"purpose":"login\ntests","expiresAt":"2999-01-01T00:00:00.000Z","staleReason":null}}"#
        ) }
        let tools = RecordingTools()
        let store = makeStore(helper, tools)
        store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        try await wait { store.feedback?.isSuccess == false }

        XCTAssertEqual(store.virtualDevices.first?.status, .stopped)
        let detail = try XCTUnwrap(store.feedback?.detail)
        XCTAssertTrue(detail.hasPrefix("Pixel is in use by “login tests” (agent) until"), detail)
        XCTAssertFalse(detail.contains("agent hint"))
        XCTAssertEqual(tools.launches, [])
    }

    func testEveryFailedStartIsReportedToWhoeverAskedForIt() async throws {
        // The menu bar opens the main window then, because only that shows the reason.
        let refusals = [
            ("LEASE_RESERVED", #"{"avd":"Pixel"}"#), ("LEASE_MAINTENANCE", "{}"), ("EMULATOR_START_FAILED", #"{"exited":true}"#),
            ("EMULATOR_BOOT_TIMEOUT", #"{"serial":"emulator-5554","log":"/x.log"}"#), ("EMULATOR_BOOT_TIMEOUT", #"{"serial":"emulator-5554"}"#),
        ]
        var helpers: [FakeHelper?] = refusals.map { code, details in FakeHelper { _, _ in failed(code, details) } }
        helpers.append(FakeHelper(capabilities: "[]") { _, _ in ok("{}") })
        helpers.append(nil)
        for (index, helper) in helpers.enumerated() {
            let store = makeStore(helper, RecordingTools())
            var failures = 0
            store.registerCreatedVirtualDevice(name: "Pixel")
            store.start(store.virtualDevices[0]) {
                XCTAssertEqual(store.feedback?.isSuccess, false)
                failures += 1
            }
            try await wait { failures > 0 }
            XCTAssertEqual(failures, 1, "case \(index)")
        }
    }

    func testARefusedStopKeepsTheEmulatorRunning() async throws {
        let helper = FakeHelper { _, _ in failed("LEASE_HELD", #"{"avd":"Pixel"}"#) }
        let store = makeStore(helper, RecordingTools())
        store.registerCreatedVirtualDevice(name: "Pixel")
        store.updateRunningStatus(using: [emulator()], sdk: stock)
        try await wait { store.virtualDevices.first?.status.runningDevice != nil }
        store.stop(store.virtualDevices[0])
        try await wait { store.feedback?.isSuccess == false }
        XCTAssertEqual(store.virtualDevices.first?.status, .running(emulator()))
    }

    func testStockRetryOnlyFollowsAConfirmedExit() async throws {
        for (details, attempts) in [(#"{"exited":true}"#, 2), (#"{"exited":true,"recover":true}"#, 1), ("{}", 1)] {
            let helper = FakeHelper { _, _ in failed("EMULATOR_START_FAILED", details) }
            let store = makeStore(helper, RecordingTools(), appearance: customized)
            store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
            try await wait { store.feedback?.isSuccess == false }
            XCTAssertEqual(helper.commands.filter { $0.first == "start" }.count, attempts, details)
            XCTAssertEqual(store.feedback?.detail.contains("choose Clear Leftover Lease") == true, details.contains("recover"), details)
            if attempts == 2 { XCTAssertEqual(helper.emulatorPaths[1], "\(stock.rootPath)/emulator/emulator") }
        }
    }

    func testClosingACustomizedEmulatorDoesNotReopenIt() async throws {
        let log = root.appendingPathComponent("start.log")
        try "INFO | Wait for emulator (pid 1) 20 seconds to shutdown gracefully before kill".write(to: log, atomically: true, encoding: .utf8)
        let helper = FakeHelper { _, _ in failed("EMULATOR_START_FAILED", #"{"exited":true,"log":"\#(log.path)"}"#) }
        let store = makeStore(helper, RecordingTools(), appearance: customized)
        store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        try await wait { store.feedback?.isSuccess == false }
        XCTAssertEqual(helper.commands.filter { $0.first == "start" }.count, 1)
        XCTAssertEqual(store.virtualDevices.first?.status, .stopped)
    }

    func testASlowBootStaysStartingForAWhile() async throws {
        let helper = FakeHelper { _, _ in failed("EMULATOR_BOOT_TIMEOUT", #"{"serial":"emulator-5554","log":"/start.log"}"#) }
        let store = makeStore(helper, RecordingTools())
        store.slowStartAllowance = .milliseconds(200)
        store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        try await wait { store.feedback?.isSuccess == false }
        XCTAssertEqual(store.virtualDevices.first?.status, .starting)
        XCTAssertEqual(store.feedback?.detail.hasPrefix("Pixel is taking a long time to start."), true)
        try await wait { store.virtualDevices.first?.status == .stopped }
    }

    func testATimeoutOnAnEmulatorThatAlreadyRanSaysNothingWasDone() async throws {
        // Without a log, the helper did not launch it.
        let helper = FakeHelper { _, _ in failed("EMULATOR_BOOT_TIMEOUT", #"{"serial":"emulator-5554"}"#) }
        for (mode, expected) in [
            (AndroidEmulatorStartMode.quickBoot, "ADBuddy did not start it"), (.coldBoot, "it was not cold booted"), (.wipeData, "its data was not wiped"),
        ] {
            let store = makeStore(helper, RecordingTools())
            store.registerCreatedVirtualDevice(name: "Pixel")
            store.start(store.virtualDevices[0], mode: mode)
            try await wait { store.feedback?.isSuccess == false }
            let detail = store.feedback?.detail ?? ""
            XCTAssertTrue(detail.hasPrefix("Pixel was already running but is not responding, so \(expected)."), detail)
        }
        let service = ADBuddyMCPService(sdkLocator: locator(), processRunner: RecordingTools(), leases: control(helper))
        do {
            _ = try await service.startEmulator(named: "Pixel", mode: .quickBoot)
            XCTFail("A start that did not happen was reported as done")
        } catch {
            let error = error as? EmulatorCreationError
            XCTAssertEqual(error?.code, "EMULATOR_NOT_RESPONDING")
            XCTAssertEqual(error?.agentMessage.contains("this call did not start it"), true)
        }
    }

    func testDeletionIsRefusedForALeasedEmulatorAndWithoutLeaseSupport() async throws {
        let held = FakeHelper { arguments, _ in
            arguments.first == "delete" ? failed("LEASE_HELD", #"{"avd":"Pixel","holder":{"purpose":"tests"}}"#) : ok(#"{"avds":[]}"#)
        }
        let store = makeStore(held, RecordingTools())
        store.registerCreatedVirtualDevice(name: "Pixel")
        await store.confirmDelete(store.virtualDevices[0])
        XCTAssertTrue(store.deletionError?.hasPrefix("Pixel is in use by “tests”") == true, store.deletionError ?? "")
        XCTAssertEqual(store.virtualDevices.map(\.name), ["Pixel"])

        try XCTSkipUnless(EmulatorLeaseControl.isAppleSilicon, "Leases need Apple silicon")
        let old = FakeHelper(capabilities: #"["dhu"]"#) { _, _ in ok("{}") }
        let oldStore = makeStore(old, RecordingTools())
        oldStore.registerCreatedVirtualDevice(name: "Pixel")
        await oldStore.confirmDelete(oldStore.virtualDevices[0])
        XCTAssertTrue(oldStore.deletionError?.contains("lacks required lease") == true, oldStore.deletionError ?? "")
        XCTAssertEqual(old.commands, [])
    }

    func testARefusalOffersClearOnlyWhenTheHelperMayClearIt() async throws {
        let stale = #"{"avd":"Pixel","holder":{"purpose":"tests","expiresAt":"2999-01-01T00:00:00.000Z","staleReason":"worktree gone"}}"#
        let live = #"{"avd":"Pixel","holder":{"purpose":"tests","expiresAt":"2999-01-01T00:00:00.000Z","staleReason":null}}"#
        for (code, details, offered) in [
            ("LEASE_RESERVED", #"{"avd":"Pixel"}"#, true), ("LEASE_NOT_GONE", #"{"avd":"Pixel","recover":true}"#, true),
            ("LEASE_HELD", stale, true), ("LEASE_HELD", live, false),
            ("LEASE_CORRUPT_RECORD", #"{"file":"/records/x.json"}"#, false), ("LEASE_LOCK_TIMEOUT", "{}", false),
        ] {
            let state = code == "LEASE_CORRUPT_RECORD" ? "corrupt" : details == live ? "leased" : details == stale ? "stale" : code == "LEASE_LOCK_TIMEOUT" ? "free" : "reserved"
            let helper = FakeHelper { arguments, _ in
                arguments.first == "start" ? failed(code, details)
                    : ok(#"{"avds":[{"name":"Pixel","aliases":[],"state":"\#(state)","holder":{"recordState":"booting"}}]}"#)
            }
            let store = makeStore(helper, RecordingTools())
            store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
            try await wait { store.feedback?.isSuccess == false && helper.commands.last == ["lease", "status"] }
            try await Task.sleep(for: .milliseconds(50))
            let detail = store.feedback?.detail ?? ""
            XCTAssertEqual(store.leaseStates["Pixel"]?.canClear == true, offered, code)
            XCTAssertEqual(detail.contains("Clear Leftover Lease"), offered, "\(code): \(detail)")
            if code == "LEASE_CORRUPT_RECORD" { XCTAssertTrue(detail.contains("/records/x.json")) }
        }
    }

    func testAFailedClearDoesNotSuggestClearingAgain() async throws {
        for code in ["LEASE_HELD", "LEASE_RESERVED", "LEASE_NOT_GONE", "LEASE_CORRUPT_RECORD", "LEASE_CONFLICTING_RECORDS", "LEASE_ENDPOINT_MISMATCH", "ADB_QUERY_FAILED"] {
            let helper = FakeHelper { arguments, _ in arguments.contains("recover") ? failed(code, #"{"recover":true}"#) : ok(#"{"avds":[]}"#) }
            let store = makeStore(helper, RecordingTools())
            await store.confirmClearLease(AndroidVirtualDevice(name: "Pixel"))
            let detail = try XCTUnwrap(store.feedback?.detail)
            XCTAssertFalse(detail.contains("Clear Leftover Lease"), "\(code): \(detail)")
            // The helper names no single file here, and the folder holds every task's lease.
            XCTAssertFalse(detail.contains("delete") || detail.contains(".androperator"), "\(code): \(detail)")
            // Only a failed query has a cause that ADBuddy cannot put better itself.
            XCTAssertEqual(detail.contains("raw message"), code == "ADB_QUERY_FAILED", detail)
        }
    }

    func testClearIsOfferedOnlyWhileTheRefusedChangeStaysUnfinished() async throws {
        let live = #"{"avds":[{"name":"Pixel","aliases":[],"state":"leased","holder":{"purpose":"tests"}}]}"#
        let busy = #"{"avds":[{"name":"Pixel","aliases":[],"state":"reserved","holder":{"recordState":"booting"}}]}"#
        for (later, status) in [(live, EmulatorLeaseState.Status.leased), (#"{"avds":[]}"#, nil)] {
            let record = root.appendingPathComponent("devices/leases/later.json")
            try? FileManager.default.removeItem(at: record)
            let helper = FakeHelper { arguments, _ in
                arguments.first == "start" ? failed("LEASE_RESERVED", #"{"avd":"Pixel"}"#)
                    : ok(FileManager.default.fileExists(atPath: record.path) ? later : busy)
            }
            let store = makeStore(helper, RecordingTools())
            store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
            try await wait { helper.commands.contains(["lease", "status"]) }
            try await Task.sleep(for: .milliseconds(50))
            XCTAssertEqual(store.leaseStates["Pixel"]?.canClear, true)
            try Data().write(to: record)
            try await wait { store.refreshLeaseStates(); return store.leaseStates["Pixel"]?.canClear != true }
            XCTAssertEqual(store.leaseStates["Pixel"]?.status, status)
        }
    }

    func testClearingDismissesTheRefusalAndAcceptsThatNothingIsLeft() async throws {
        let helper = FakeHelper { arguments, _ in
            arguments.first == "start" ? failed("LEASE_RESERVED", #"{"avd":"Pixel"}"#)
                : arguments.contains("recover") ? failed("LEASE_NOT_FOUND", "{}") : ok(#"{"avds":[]}"#)
        }
        let store = makeStore(helper, RecordingTools())
        store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        try await wait { store.feedback?.isSuccess == false }
        await store.confirmClearLease(store.virtualDevices[0])
        XCTAssertNil(store.feedback)
        XCTAssertNil(store.leaseStates["Pixel"])
    }

    func testPhoneAndCreationRefusalsNeverMentionClearing() {
        let stale = EmulatorLeaseHolder(purpose: "tests", owner: nil, expiresAt: nil, isStale: true)
        var phone = EmulatorHelperErrorDetails(holder: stale)
        phone.phone = "serial"
        XCTAssertEqual(EmulatorLeaseMessage.text(code: "LEASE_HELD", details: phone), "This phone was left leased by “tests”.")
        for code in ["LEASE_HELD", "LEASE_RESERVED", "LEASE_CONFLICTING_RECORDS", "LEASE_NOT_GONE", "EMULATOR_START_FAILED"] {
            let text = EmulatorLeaseMessage.text(code: code, details: .init(avd: "New", recover: true, holder: stale))
            XCTAssertEqual(text?.contains("Clear"), false, code)
        }
    }

    func testAFailedReadingIsRetriedWithoutARecordChange() async throws {
        let helper = FakeHelper { _, count in
            count == 1 ? failed("ADB_QUERY_FAILED", "{}")
                : ok(#"{"avds":[{"name":"Pixel","aliases":[],"state":"stopping","holder":{"purpose":"tests","staleReason":"stuck stopping"}},{"name":"Bad","aliases":[],"state":"corrupt","holder":null}]}"#)
        }
        let store = makeStore(helper, RecordingTools())
        store.leaseRetryDelay = 0.3
        store.refreshLeaseStates()
        try await wait { helper.commands.count == 1 }
        try await Task.sleep(for: .milliseconds(100))
        store.refreshLeaseStates()
        XCTAssertEqual(helper.commands.count, 1)
        try await wait { store.refreshLeaseStates(); return !store.leaseStates.isEmpty }
        XCTAssertEqual(store.leaseStates.mapValues(\.status), ["Pixel": .stale, "Bad": .damaged])
        XCTAssertEqual(store.leaseStates["Bad"]?.canClear, false)
    }

    func testAnExitDuringStartupShowsTheEmulatorsOwnLog() async throws {
        let log = root.appendingPathComponent("start.log")
        try "FATAL | not enough space to create userdata".write(to: log, atomically: true, encoding: .utf8)
        let helper = FakeHelper { _, _ in failed("EMULATOR_START_FAILED", #"{"exited":true,"log":"\#(log.path)"}"#) }
        let store = makeStore(helper, RecordingTools())
        store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        try await wait { store.feedback?.isSuccess == false }
        XCTAssertTrue(store.feedback?.detail.contains("not enough space") == true)
    }

    func testWithoutLeaseRecordsTheSDKIsUsedDirectly() async throws {
        try FileManager.default.removeItem(at: root.appendingPathComponent("devices/fleet.lock"))
        let helper = FakeHelper { _, _ in failed("LEASE_HELD", "{}") }
        let tools = RecordingTools()
        makeStore(helper, tools).registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        XCTAssertEqual(tools.launches, [["-avd", "Pixel"]])
        XCTAssertEqual(helper.commands, [])
    }

    func testAMissingHelperNeverFallsBackToTheSDK() async throws {
        let tools = RecordingTools()
        let store = makeStore(nil, tools)
        store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        XCTAssertEqual(store.virtualDevices.first?.status, .stopped)
        XCTAssertEqual(store.feedback?.detail, "Node missing")
        XCTAssertEqual(tools.launches, [])
    }

    func testStopDeleteAndMCPNeverFallBackToTheSDKEither() async throws {
        let tools = RecordingTools()
        tools.devices = "emulator-5554\tdevice\n"
        let store = makeStore(nil, tools)
        store.registerCreatedVirtualDevice(name: "Pixel")
        store.updateRunningStatus(using: [emulator()], sdk: stock)
        try await wait { store.virtualDevices.first?.status.runningDevice != nil }
        store.stop(store.virtualDevices[0])
        try await wait { store.feedback?.isSuccess == false }
        XCTAssertEqual(store.virtualDevices.first?.status, .running(emulator()))

        let deleting = makeStore(nil, tools)
        deleting.registerCreatedVirtualDevice(name: "Pixel")
        await deleting.confirmDelete(deleting.virtualDevices[0])
        XCTAssertEqual(deleting.deletionError, "Node missing")

        let service = ADBuddyMCPService(sdkLocator: locator(), processRunner: tools, leases: control(nil))
        for action in [
            { try await service.startEmulator(named: "Pixel", mode: .quickBoot) }, { try await service.stopEmulator(serial: "emulator-5554") },
        ] as [() async throws -> Data] {
            do {
                _ = try await action()
                XCTFail("The SDK tools were used without the helper")
            } catch {
                XCTAssertEqual(error.localizedDescription, "Node missing")
            }
        }
        XCTAssertEqual(tools.launches, [])
        XCTAssertFalse(tools.commands.contains { $0.contains("kill") || $0.contains("delete") })
    }

    func testMCPWithoutLeaseRecordsUsesTheSDKDirectly() async throws {
        try FileManager.default.removeItem(at: root.appendingPathComponent("devices/fleet.lock"))
        let helper = FakeHelper { _, _ in failed("LEASE_HELD", "{}") }
        let tools = RecordingTools()
        // The MCP service launches through the real launcher, so only an emulator that already runs is started here.
        tools.devices = "emulator-5554\tdevice\n"
        let service = ADBuddyMCPService(sdkLocator: locator(), processRunner: tools, leases: control(helper))
        let started = try JSONSerialization.jsonObject(with: await service.startEmulator(named: "Pixel", mode: .quickBoot)) as? [String: String]
        XCTAssertEqual(started, ["name": "Pixel", "mode": "quick_boot", "serial": "emulator-5554", "state": "running"])
        let stopped = try JSONSerialization.jsonObject(with: await service.stopEmulator(serial: "emulator-5554")) as? [String: String]
        XCTAssertEqual(stopped, ["serial": "emulator-5554", "state": "stopping"])
        XCTAssertTrue(tools.commands.contains { $0.contains("kill") })
        XCTAssertEqual(helper.commands, [])
    }

    func testAHelperWithoutLeasesIsRefused() async throws {
        let helper = FakeHelper(capabilities: #"["dhu"]"#) { _, _ in ok("{}") }
        let store = makeStore(helper, RecordingTools())
        store.registerCreatedVirtualDevice(name: "Pixel", startAfterCreation: true)
        try await wait { store.feedback?.isSuccess == false }
        XCTAssertTrue(store.feedback?.detail.contains("lacks required lease") == true)
        XCTAssertEqual(helper.commands, [])
    }

    func testHoldersAreReadWhenRecordsChangeAndSurviveAFailedReading() async throws {
        let helper = FakeHelper { _, count in count == 1 ? ok(#"""
        {"avds":[
        {"name":"Live","aliases":["Live2"],"state":"leased","holder":{"purpose":"tests","owner":null,"expiresAt":"2999-01-01T00:00:00.000Z","staleReason":null,"recordState":"ready"}},
        {"name":"Old","aliases":[],"state":"stale","holder":{"purpose":"tests","expiresAt":"2001-01-01T00:00:00.000Z","staleReason":"expired","recordState":"ready"}},
        {"name":"Broken","aliases":[],"state":"reserved","holder":{"recordState":"failed"}},
        {"name":"Booting","aliases":[],"state":"reserved","holder":{"recordState":"booting"}},
        {"name":"Free","aliases":[],"state":"free","holder":null}]}
        """#) : failed("LEASE_LOCK_TIMEOUT", "{}") }
        let store = makeStore(helper, RecordingTools())
        store.refreshLeaseStates()
        try await wait { !store.leaseStates.isEmpty }
        XCTAssertEqual(store.leaseStates.mapValues(\.status), ["Live": .leased, "Live2": .leased, "Old": .stale, "Broken": .leftover])
        XCTAssertEqual(store.leaseStates["Live"]?.canClear, false)
        XCTAssertEqual(store.leaseStates["Old"]?.canClear, true)
        store.requestClearLease(AndroidVirtualDevice(name: "Live"))
        XCTAssertNil(store.clearLeaseConfirmationVirtualDevice)

        store.refreshLeaseStates()
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(helper.commands.count, 1)

        try Data().write(to: root.appendingPathComponent("devices/leases/x.json"))
        store.refreshLeaseStates()
        try await wait { helper.commands.count == 2 }
        XCTAssertEqual(store.leaseStates.count, 4)
    }

    func testClearingALeaseRunsRecover() async throws {
        let helper = FakeHelper { arguments, _ in
            arguments.contains("recover") ? ok(#"{"avd":"Pixel","recovered":true,"records":[]}"#) : ok(#"{"avds":[]}"#)
        }
        let store = makeStore(helper, RecordingTools())
        await store.confirmClearLease(AndroidVirtualDevice(name: "Pixel"))
        XCTAssertEqual(helper.commands.first, ["lease", "recover", "--avd", "Pixel"])
        XCTAssertNil(store.feedback)
    }

    func testAnExpiredLeaseReadsAsLeftOver() {
        let holder = EmulatorLeaseHolder(purpose: "tests", owner: nil, expiresAt: Date(timeIntervalSince1970: 100))
        let state = EmulatorLeaseState(status: .leased, holder: holder)
        XCTAssertEqual(state.resolved(at: Date(timeIntervalSince1970: 99)).status, .leased)
        XCTAssertEqual(state.resolved(at: Date(timeIntervalSince1970: 100)).status, .stale)
    }

    func testRowLabelsPutTheTimeBeforeTheTask() {
        let now = Date()
        let holder = EmulatorLeaseHolder(purpose: "tests", owner: "agent", expiresAt: now.addingTimeInterval(1))
        let time = holder.expiry(now: now)!
        XCTAssertEqual(EmulatorLeaseState(status: .leased, holder: holder).label(now: now), "In use until \(time) by “tests” (agent)")
        XCTAssertEqual(EmulatorLeaseState(status: .stale, holder: holder).label(now: now), "Left leased by “tests” (agent)")
    }

    func testHolderTextFromOtherProgramsIsOneShortPlainLine() {
        let holder = EmulatorLeaseHolder(purpose: "a\n\u{202E}b\t c" + String(repeating: "x", count: 200), owner: " \n", expiresAt: nil)
        XCTAssertEqual(holder.purpose?.hasPrefix("a b c"), true)
        XCTAssertEqual(holder.purpose?.count, 80)
        XCTAssertNil(holder.owner)
    }

    func testMCPStartsAndStopsThroughTheHelper() async throws {
        let helper = FakeHelper { arguments, _ in
            arguments.first == "start"
                ? ok(#"{"avdName":"Pixel","serial":"emulator-5556","booted":true,"started":true}"#)
                : failed("LEASE_HELD", #"{"avd":"Pixel","holder":{"purpose":"tests"}}"#)
        }
        let tools = RecordingTools()
        let service = ADBuddyMCPService(sdkLocator: locator(), processRunner: tools, leases: control(helper))
        let started = try JSONSerialization.jsonObject(with: await service.startEmulator(named: "Pixel", mode: .coldBoot)) as? [String: String]
        XCTAssertEqual(started, ["name": "Pixel", "mode": "cold_boot", "serial": "emulator-5556", "state": "running"])
        tools.devices = "emulator-5556\tdevice\n"
        do {
            _ = try await service.stopEmulator(serial: "emulator-5556")
            XCTFail("A leased emulator was stopped")
        } catch {
            XCTAssertTrue(error.localizedDescription.hasPrefix("Pixel is in use by “tests”"), error.localizedDescription)
        }
        XCTAssertEqual(helper.commands, [["start", "Pixel", "--mode", "cold"], ["stop", "--serial", "emulator-5556"]])
        let refusal = await toolError(from: ADBuddyMCPServer(service: service), stopping: "emulator-5556")
        XCTAssertEqual(refusal["code"], "LEASE_HELD")
        XCTAssertEqual(refusal["error"], "Pixel is in use by “tests”. Use another emulator, or wait until this one is free. Do not stop it.")
        XCTAssertFalse(tools.commands.contains { $0.contains("kill") })
    }

    func testMCPAsksTheHelperAboutAnEmulatorThatAlreadyRuns() async throws {
        let tools = RecordingTools()
        tools.devices = "emulator-5554\tdevice\n"
        let held = FakeHelper { _, _ in failed("LEASE_HELD", #"{"avd":"Pixel","holder":{"purpose":"tests"}}"#) }
        let service = ADBuddyMCPService(sdkLocator: locator(), processRunner: tools, leases: control(held))
        do {
            _ = try await service.startEmulator(named: "Pixel", mode: .quickBoot)
            XCTFail("Another task's emulator was handed over")
        } catch {
            XCTAssertEqual((error as? EmulatorCreationError)?.code, "LEASE_HELD")
        }
        let free = FakeHelper { _, _ in ok(#"{"avdName":"Pixel","serial":"emulator-5554","booted":true,"started":false}"#) }
        let freeService = ADBuddyMCPService(sdkLocator: locator(), processRunner: tools, leases: control(free))
        let started = try JSONSerialization.jsonObject(with: await freeService.startEmulator(named: "Pixel", mode: .quickBoot)) as? [String: String]
        XCTAssertEqual(started?["serial"], "emulator-5554")
        // Otherwise an agent could take it for its own and stop it when it finishes.
        XCTAssertEqual(started?["note"]?.hasPrefix("It was already running, so this call did not start it."), true)
        do {
            _ = try await freeService.startEmulator(named: "Pixel", mode: .coldBoot)
            XCTFail("A cold boot that did not happen was reported as done")
        } catch {
            let error = error as? EmulatorCreationError
            XCTAssertEqual(error?.code, "EMULATOR_ALREADY_RUNNING")
            XCTAssertEqual(error?.agentMessage, "Pixel already runs as emulator-5554, so it was left as it is. Someone may be using it: use it only if you started it, and otherwise use another emulator.")
        }
        XCTAssertEqual(tools.launches, [])
    }

    func testAgentsAreNeverToldToStopATaskOrRemoveItsRecord() {
        var details = EmulatorHelperErrorDetails(avd: "Pixel", recover: true, holder: .init(purpose: "tests", owner: nil, expiresAt: nil, isStale: true))
        details.file = "/records/x.json"
        for code in [
            "LEASE_HELD", "LEASE_CORRUPT_RECORD", "LEASE_RESERVED", "LEASE_CONFLICTING_RECORDS", "LEASE_NOT_GONE", "LEASE_MAINTENANCE",
            "LEASE_LOCK_TIMEOUT", "LEASE_ENDPOINT_MISMATCH", "LEASE_HELPER_UNAVAILABLE", "ADB_QUERY_FAILED", "EMULATOR_UNKNOWN_AVD",
            "EMULATOR_ALREADY_RUNNING", "EMULATOR_NOT_RESPONDING", "EMULATOR_BOOT_TIMEOUT", "EMULATOR_START_FAILED", "PHONE_ON_HOLD",
        ] {
            for stale in [true, false] {
                details.holder = .init(purpose: "tests", owner: nil, expiresAt: nil, isStale: stale)
                let text = EmulatorCreationError("raw", code: code, details: details).agentMessage
                let advice = text.replacingOccurrences(of: "Do not stop it", with: "").lowercased()
                XCTAssertFalse(["stop it", "close", "delete", "clear leftover", "window"].contains(where: advice.contains), "\(code): \(text)")
            }
        }
        XCTAssertTrue(EmulatorCreationError("raw", code: "LEASE_CORRUPT_RECORD", details: details).agentMessage.contains("/records/x.json"))
    }

    func testAFailedQueryNamesTheEmulatorAndKeepsTheCause() {
        var details = EmulatorHelperErrorDetails()
        XCTAssertNil(EmulatorLeaseMessage.text(code: "ADB_QUERY_FAILED", message: "adb: cannot bind", details: details))
        details.serial = "emulator-5556"
        let text = EmulatorLeaseMessage.text(code: "ADB_QUERY_FAILED", message: "console timed out", details: details)
        XCTAssertEqual(text, "emulator-5556 did not answer, so ADBuddy cannot tell which emulators are in use.\n\nconsole timed out")
    }

    func testAnUnfinishedCreationOrDeletionSaysSo() {
        var details = EmulatorHelperErrorDetails(recover: true)
        details.name = "Pixel"
        details.stderr = "Error: permission denied\n"
        let text = EmulatorLeaseMessage.text(code: "LEASE_NOT_GONE", details: details)
        XCTAssertEqual(text, "Creating or deleting Pixel did not finish cleanly, so its files may be incomplete.\n\nError: permission denied")
    }

    // MARK: Fakes

    private func locator() -> AndroidSDKLocator {
        AndroidSDKLocator(environment: ["ANDROID_HOME": stock.rootPath], pathExists: { _ in true }, isExecutable: { _ in true })
    }

    private func control(_ helper: FakeHelper?) -> EmulatorLeaseControl {
        EmulatorLeaseControl(root: root.appendingPathComponent("devices")) { sdk in
            guard let helper else { throw EmulatorCreationError("Node missing", kind: .nodeRuntime) }
            return helper.client(sdk)
        }
    }

    private func makeStore(_ helper: FakeHelper?, _ tools: RecordingTools, appearance: AndroidSDK? = nil) -> EmulatorStore {
        EmulatorStore(sdkLocator: locator(), processRunner: tools, applicationLauncher: tools, appearanceSDK: { _ in appearance }, leases: control(helper))
    }

    private func emulator() -> AndroidDevice {
        ADBDeviceParser.parse("List of devices attached\nemulator-5554\tdevice\n").first!
    }

    private func wait(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        for _ in 0..<300 where !condition() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition(), "Timed out", file: file, line: line)
    }
}

private func toolError(from server: ADBuddyMCPServer, stopping serial: String) async -> [String: String] {
    let response = await server.callTool(["name": "stop_emulator", "arguments": ["serial": serial]] as [String: Any])
    return response["structuredContent"] as? [String: String] ?? [:]
}

private func ok(_ data: String) -> ProcessResult { result(#"{"protocolVersion":1,"ok":true,"data":\#(data)}"#, 0) }
private func failed(_ code: String, _ details: String) -> ProcessResult {
    result(#"{"protocolVersion":1,"ok":false,"error":{"code":"\#(code)","message":"raw message","hint":"agent hint","details":\#(details)}}"#, 1)
}
private func result(_ output: String, _ status: Int32) -> ProcessResult {
    ProcessResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: status, durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
}

private final class FakeHelper: @unchecked Sendable {
    private let lock = NSLock()
    private var calls: [([String], String?)] = []
    private let capabilities: String
    private let respond: @Sendable ([String], Int) -> ProcessResult

    init(capabilities: String = #"["lease"]"#, respond: @escaping @Sendable ([String], Int) -> ProcessResult) {
        self.capabilities = capabilities
        self.respond = respond
    }

    var commands: [[String]] { lock.withLock { calls.map(\.0) } }
    var emulatorPaths: [String?] { lock.withLock { calls.map(\.1) } }

    func client(_ sdk: AndroidSDK) -> EmulatorHelperClient {
        EmulatorHelperClient(invocation: .init(
            node: "/node", script: "/cli.js", environment: ["EMULATOR_PATH": "\(sdk.rootPath)/emulator/emulator"]
        )) { _, arguments, environment in
            if arguments == ["--version"] { return result("v24.0.0", 0) }
            let command = Array(arguments.dropFirst())
            if command == ["--version"] {
                return ok(#"{"name":"@androperator/emulator","version":"0.4.1","capabilities":\#(self.capabilities)}"#)
            }
            let count = self.lock.withLock {
                self.calls.append((command, environment["EMULATOR_PATH"]))
                return self.calls.count
            }
            return self.respond(command, count)
        }
    }
}

private final class RecordingTools: ProcessRunning, ApplicationProcessLaunching, @unchecked Sendable {
    private let lock = NSLock()
    private var ran: [[String]] = []
    private var launched: [[String]] = []
    private var deviceLines = ""

    var commands: [[String]] { lock.withLock { ran } }
    var launches: [[String]] { lock.withLock { launched } }
    var devices: String {
        get { lock.withLock { deviceLines } }
        set { lock.withLock { deviceLines = newValue } }
    }

    func run(executablePath: String, arguments: [String]) async -> ProcessResult {
        let devices = lock.withLock { ran.append(arguments); return deviceLines }
        if arguments == ["-list-avds"] { return result("Pixel\n", 0) }
        if arguments.first == "devices" { return result("List of devices attached\n\(devices)", 0) }
        return result("Pixel\nOK\n", 0)
    }

    func launch(executablePath: String, arguments: [String], environment: [String: String]?, onExit: ApplicationProcessExitHandler?) throws {
        lock.withLock { launched.append(arguments) }
    }
}
