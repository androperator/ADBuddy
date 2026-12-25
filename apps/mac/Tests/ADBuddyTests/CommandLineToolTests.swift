import Foundation
import XCTest
@testable import ADBuddyCore

/// The saved answers are the ones that the command's own tests check.
final class CommandLineToolTests: XCTestCase {
    private var folder: URL!
    private var program: URL { folder.appendingPathComponent("adbuddy") }
    private var tool: CommandLineTool { CommandLineTool(executablePath: program.path) }
    private let sdk = AndroidSDK(rootPath: "/my sdk", adbPath: "/my sdk/platform-tools/adb", source: .androidHome)

    override func setUpWithError() throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("ADBuddyTool-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: folder)
    }

    private static func device(_ serial: String, transportID: String? = "7") -> AndroidDevice {
        .init(serial: serial, displayName: serial, connectionState: .connected, kind: .physical, model: nil, product: nil,
              deviceCodeName: nil, transportID: transportID)
    }

    // MARK: One list

    func testReadsEveryKindOfDevice() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/devices.json""#)

        let devices = try await list().get()

        XCTAssertEqual(devices, Self.contractDevices)
        XCTAssertEqual(devices.map(\.isUsable), [true, false, true, false, true])
        XCTAssertEqual(devices.map(\.supportsSystemActions), [true, false, true, false, false])
        XCTAssertEqual(try text("arguments"), "devices\n--sdk\n/my sdk\n--watch\n")
    }

    func testAFailureKeepsWhatADBSaid() async throws {
        try write(#"cat "$contract/devices-failed.json"; exit 1"#)
        let result = try await list()
        XCTAssertEqual(result, .failure(.init(
            code: "ADB_FAILED", message: "adb exited with status 1.\n\ncannot connect to daemon"
        )))
    }

    func testAnswersThatAreNoListAreFailures() async throws {
        for (script, expected) in [
            ("exit 3", CommandLineToolError.stopped),
            ("echo 'not JSON'", .stopped),
            (#"echo '{"protocolVersion":2,"ok":true,"data":{"devices":[]}}'"#, .otherVersion),
        ] {
            try write(script)
            let updates = await collect(tool.deviceUpdates(sdk: sdk))
            XCTAssertEqual(updates, [.failure(expected)], script)
        }
    }

    func testUnknownFieldsKindsAndStatesAreAccepted() async throws {
        try write(#"""
        echo '{"protocolVersion":1,"ok":true,"new":1,"data":{"devices":[{"serial":"X","adbState":"dancing","state":"new",'\
        '"kind":"toaster","name":"Toaster","model":null,"product":null,"device":null,"transportId":null,"avd":null,"droidsim":null}]}}'
        """#)
        let device = try await list().get().first
        XCTAssertEqual(device?.kind, .physical)
        XCTAssertEqual(device?.connectionState, .unknown("dancing"))
    }

    func testAMissingProgramSaysHowToRepairTheApp() async {
        let updates = await collect(tool.deviceUpdates(sdk: sdk))
        XCTAssertEqual(updates, [.failure(.missing)])
    }

    // MARK: Screenshots

    func testAsksForAndReadsEveryImage() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/screenshot.json""#)

        let output = try await screenshot(
            framing: .init(addsFrame: true, alsoSavesOriginal: true, overlaysDeviceDetails: true),
            output: .init(alsoSavesFiftyPercentCopy: true)
        ).get()

        let name = "/shots/Pixel-9_2026-12-25_093005_042"
        XCTAssertEqual(output.originalFileURL?.path, "\(name).png")
        XCTAssertEqual(output.primaryFileURL.path, "\(name)_framed.png")
        XCTAssertEqual(output.fiftyPercentFileURL?.path, "\(name)_framed_50.png")
        XCTAssertEqual(try text("arguments"), """
        screenshot
        --sdk=/my sdk
        --device=-S 1
        --transport-id=7
        --folder=/my shots
        --frame
        --original
        --label
        --half-size

        """)
    }

    func testAsksForAPlainScreenshot() async throws {
        try write(#"""
        printf '%s\n' "$@" >"$folder/arguments"
        echo '{"protocolVersion":1,"ok":true,"data":{"output":"/a.png","original":null,"halfSize":null,"new":1}}'
        """#)

        let output = try await screenshot().get()

        XCTAssertEqual(output, .init(primaryFileURL: URL(fileURLWithPath: "/a.png"), originalFileURL: nil))
        XCTAssertEqual(try text("arguments"), "screenshot\n--sdk=/my sdk\n--device=-S 1\n--transport-id=7\n--folder=/my shots\n")
    }

    func testAScreenshotWithoutAnAnswerIsAFailure() async throws {
        let failure = { (code: String) in
            #"echo '{"protocolVersion":1,"ok":false,"error":{"code":"\#(code)","message":"No."}}'; exit 1"#
        }
        for (script, expected) in [
            (failure("DEVICE_NOT_READY"), CommandLineToolError(code: "DEVICE_NOT_READY", message: "No.")),
            (failure("MEDIA_HELPER_MISSING"), .init(
                code: "MEDIA_HELPER_MISSING", message: "Part of ADBuddy is missing. Rebuild or reinstall ADBuddy."
            )),
            ("exit 3", .noScreenshot),
            (#"echo '{"protocolVersion":1,"ok":true,"data":{}}'"#, .noScreenshot),
            (#"echo '{"protocolVersion":2,"ok":true,"data":{"output":"/a.png"}}'"#, .otherVersion),
        ] {
            try write(script)
            let result = await screenshot()
            XCTAssertEqual(result, .failure(expected), script)
        }
        try FileManager.default.removeItem(at: program)
        let result = await screenshot()
        XCTAssertEqual(result, .failure(.missing))
    }

    private func screenshot(
        framing: ScreenshotFramingOptions = .disabled,
        output: ScreenshotOutputOptions = .standard
    ) async -> ScreenshotResult {
        await tool.screenshot(
            ofDevice: Self.device("-S 1"), sdk: sdk, in: URL(fileURLWithPath: "/my shots"), framing: framing, output: output
        )
    }

    // MARK: Updates

    func testFollowsEveryUpdate() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/devices-watch.jsonl""#)

        let updates = await collect(tool.deviceUpdates(sdk: sdk))

        XCTAssertEqual(updates, [
            .success(Self.contractDevices),
            .failure(.init(code: "ADB_FAILED", message: "adb exited with status 0.")),
            .success([]),
        ])
        XCTAssertEqual(try text("arguments"), "devices\n--sdk\n/my sdk\n--watch\n")
    }

    func testPutsLinesTogether() async throws {
        try write(#"""
        IFS= read -r line <"$contract/devices.json"
        long=$(printf '%070000d' 0)
        start='{"protocolVersion":1,"event":"devices","long":"'$long'",'
        rest='"data":{"devices":[]}}'
        printf '%s' "$start"; sleep 0.2; printf '%s\n%s%s\n' "$rest" "$start" "$rest"
        echo '{"protocolVersion":1,"event":"new"}'
        echo '{"protocolVersion":1,"ok":true,"data":{}}'
        """#)
        let updates = await collect(tool.deviceUpdates(sdk: sdk))
        XCTAssertEqual(updates, [.success([]), .success([])])
    }

    func testReportsAnEndWithoutALastLine() async throws {
        try write(#"head -n 1 "$contract/devices-watch.jsonl"; kill -9 $$"#)
        let updates = await collect(tool.deviceUpdates(sdk: sdk))
        XCTAssertEqual(updates, [.success(Self.contractDevices), .failure(.stopped)])
    }

    func testAnUnreadableListIsAFailureUntilTheNextOne() async throws {
        try write(#"""
        echo '{"protocolVersion":1,"event":"devices","data":{"devices":[{"serial":"X"}]}}'
        echo '{"protocolVersion":1,"event":"devices","data":{"devices":[]}}'
        echo '{"protocolVersion":1,"ok":true,"data":{}}'
        """#)
        let updates = await collect(tool.deviceUpdates(sdk: sdk))
        XCTAssertEqual(updates, [.failure(.unreadable), .success([])])
    }

    func testReportsAFinalFailure() async throws {
        try write(#"cat "$contract/devices-failed.json"; exit 1"#)
        let updates = await collect(tool.deviceUpdates(sdk: sdk))
        XCTAssertEqual(updates.count, 1)
        guard case .failure(let error) = updates.first else { return XCTFail("\(updates)") }
        XCTAssertEqual(error.code, "ADB_FAILED")
    }

    /// The command ends when its input closes. Nothing else may hold that open: an emulator that
    /// was started by the app outlives it.
    func testCancelingClosesTheInputEvenIfAnotherProgramStillRuns() async throws {
        try write(#"head -n 1 "$contract/devices-watch.jsonl"; cat >/dev/null; echo ended >"$folder/ended""#)
        let first = expectation(description: "the first list")
        let updates = tool.deviceUpdates(sdk: sdk)
        let reading = Task {
            for await _ in updates { first.fulfill() }
        }
        await fulfillment(of: [first], timeout: 10)

        let other = Process()
        other.executableURL = URL(fileURLWithPath: "/bin/sleep")
        other.arguments = ["60"]
        try other.run()
        defer { other.terminate() }
        XCTAssertFalse(FileManager.default.fileExists(atPath: folder.appendingPathComponent("ended").path))

        reading.cancel()
        try await wait(for: "ended")
        XCTAssertTrue(other.isRunning)
    }

    // MARK: Mirroring

    @MainActor
    private static func mirror(
        _ tool: CommandLineTool, _ sdk: AndroidSDK, _ access: DeviceAccess = .control
    ) async -> (started: [Int32], result: MirrorResult) {
        var started: [Int32] = []
        let result = await tool.mirror(device: Self.device("-S 1"), sdk: sdk, access: access) { started.append($0) }
        return (started, result)
    }

    func testMirrorsUntilTheWindowCloses() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/mirror.jsonl""#)
        for (access, option) in [
            (DeviceAccess.control, ""), (.viewOnly, "--view-only\n"), (.controlDespiteLease, "--ignore-lease\n"),
        ] {
            let (started, result) = await Self.mirror(tool, sdk, access)
            XCTAssertEqual(started, [4711])
            XCTAssertNoThrow(try result.get())
            XCTAssertEqual(try text("arguments"), "mirror\n--sdk=/my sdk\n--device=-S 1\n--transport-id=7\n\(option)")
        }
    }

    func testAMirrorOfSomebodyElsesDeviceSaysWhoHasIt() async throws {
        try write(#"cat "$contract/lease-held.json"; exit 1"#)
        guard case let .failure(error) = await Self.mirror(tool, sdk).result else { return XCTFail("It was allowed") }
        XCTAssertTrue(error.isAboutLease)
        XCTAssertEqual(error.message, "PHONE1 is leased for tests.\n\nIn use by: /work")
    }

    func testAMirrorThatFailsSaysWhy() async throws {
        let failure = { (code: String, details: String) in
            #"echo '{"protocolVersion":1,"ok":false,"error":{"code":"\#(code)","message":"No.","details":\#(details)}}'; exit 1"#
        }
        for (script, expected) in [
            (failure("MIRROR_FAILED", #"{"recorderOutput":"ERROR: Demuxer error"}"#),
             CommandLineToolError(code: "MIRROR_FAILED", message: "No.\n\nERROR: Demuxer error")),
            // The message names the file.
            (failure("OUTPUT_FAILED", #"{"output":"/shots"}"#), .init(code: "OUTPUT_FAILED", message: "No.")),
            (failure("RECORDER_MISSING", "{}"),
             .init(code: "RECORDER_MISSING", message: "Part of ADBuddy is missing. Rebuild or reinstall ADBuddy.")),
            (#"head -n 1 "$contract/mirror.jsonl"; exit 3"#, .mirrorStopped),
        ] {
            try write(script)
            guard case let .failure(error) = await Self.mirror(tool, sdk).result else { return XCTFail(script) }
            XCTAssertEqual(error, expected)
            XCTAssertFalse(error.isAboutLease)
        }
        try FileManager.default.removeItem(at: program)
        guard case .failure(.missing) = await Self.mirror(tool, sdk).result else { return XCTFail("There is no program") }
    }

    /// So that the app does not quit before its mirrors are closed.
    func testCancelingAMirrorWaitsForItsEnd() async throws {
        try write(#"""
        head -n 1 "$contract/mirror.jsonl"; echo yes >"$folder/started"
        cat >/dev/null; sleep 0.3; echo yes >"$folder/ended"; tail -n 1 "$contract/mirror.jsonl"
        """#)
        let tool = tool
        let sdk = sdk
        // Swift 6.3 cannot compile this with `Self`.
        let mirroring = Task { await CommandLineToolTests.mirror(tool, sdk) }
        try await wait(for: "started")
        mirroring.cancel()
        let (started, result) = await mirroring.value
        XCTAssertEqual(started, [4711])
        XCTAssertNoThrow(try result.get())
        XCTAssertEqual(try text("ended"), "yes\n")
    }

    // MARK: Recording

    private func request(
        taps: Bool = false,
        frame: ScreenRecordingFramingOptions = .disabled,
        access: DeviceAccess = .control
    ) -> ScreenRecordingRequest {
        ScreenRecordingRequest(
            device: Self.device("-S 1"), sdk: sdk, folder: URL(fileURLWithPath: "/my shots"),
            options: .init(bitRateMegabitsPerSecond: 12, resolution: .fiftyPercent, showsTaps: taps),
            framing: frame, access: access
        )
    }

    @MainActor
    private static func record(
        _ tool: CommandLineTool, _ request: ScreenRecordingRequest
    ) async -> (stages: [ScreenRecordingStage], result: ScreenRecordingResult) {
        var stages: [ScreenRecordingStage] = []
        let result = await tool.record(request) { stages.append($0) }
        return (stages, result)
    }

    /// Known before the frames are drawn, unlike the other warning in the saved answer.
    private static let endedEarly = "The recording ended early: PHONE1 was disconnected, or stopped sending its screen."

    func testRecordsWithTheOptionsAndGivesEveryClip() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/record.jsonl""#)
        let framed = ScreenRecordingFramingOptions(addsFrame: true, overlaysDeviceDetails: true)
        for (request, options) in [
            (request(), ""),
            (request(frame: framed), "--frame\n--label\n"),
            (request(frame: .init(addsFrame: true)), "--frame\n"),
            // There is nothing to write a label on.
            (request(frame: .init(addsFrame: false, overlaysDeviceDetails: true)), ""),
            (request(taps: true), "--show-taps\n"),
            (request(taps: true), "--show-taps\n"),
            (request(taps: true, access: .controlDespiteLease), "--show-taps\n--ignore-lease\n"),
            // Neither changes the device, so neither needs it.
            (request(taps: true, access: .viewOnly), ""),
            (request(access: .controlDespiteLease), ""),
        ] {
            let (stages, result) = await Self.record(tool, request)
            XCTAssertEqual(stages, [.started, .saved(warning: Self.endedEarly)])
            let output = try result.get()
            let base = "/shots/Pixel-9_2026-12-25_093005_042_0"
            XCTAssertEqual(output.clips, [
                .init(primaryFileURL: URL(fileURLWithPath: base + "1_framed.mp4"),
                      originalFileURL: URL(fileURLWithPath: base + "1.mp4")),
                .init(primaryFileURL: URL(fileURLWithPath: base + "2.mp4"), originalFileURL: nil),
            ])
            XCTAssertEqual(output.savedFileURLs.count, 3)
            XCTAssertEqual(output.warning, Self.endedEarly + " "
                + "Pixel-9_2026-12-25_093005_042_02.mp4: The clip has no frame: adbuddy-media stopped without an answer.")
            XCTAssertEqual(try text("arguments"), "record\n--sdk=/my sdk\n--device=-S 1\n--transport-id=7\n--folder=/my shots\n"
                + "--bit-rate=12\n--scale=50\n" + options)
        }
    }

    func testARecordingThatFailsSaysWhy() async throws {
        for (script, expected, stages) in [
            (#"cat "$contract/record-failed.jsonl"; exit 1"#,
             CommandLineToolError(code: "RECORDING_FAILED", message: "Nothing could be recorded."),
             [ScreenRecordingStage.started]),
            (#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"RECORDING_FAILED","message":"Nothing.","details":{"showTaps":"Show taps is still on.","recorderOutput":" gone "}}}'; exit 1"#,
             .init(code: "RECORDING_FAILED", message: "Nothing.\n\nShow taps is still on.\n\ngone"), []),
            (#"head -n 1 "$contract/record.jsonl"; exit 3"#, .recordingStopped, [.started]),
            (#"echo '{"protocolVersion":1,"ok":true,"data":{"clips":[],"warnings":[]}}'"#, .recordingStopped, []),
        ] {
            try write(script)
            let (seen, result) = await Self.record(tool, request())
            XCTAssertEqual(result, .failure(expected))
            XCTAssertEqual(seen, stages)
        }
        try write(#"cat "$contract/lease-held.json"; exit 1"#)
        guard case let .failure(error) = await Self.record(tool, request(taps: true)).result else {
            return XCTFail("It was allowed")
        }
        XCTAssertTrue(error.isAboutLease)
    }

    func testKeepsWhatIsSafeWhenTheCommandDiesAfterwards() async throws {
        try write(#"head -n 2 "$contract/record.jsonl"; kill -9 $$"#)
        for hasFrame in [false, true] {
            let (stages, result) = await Self.record(tool, request(frame: .init(addsFrame: hasFrame, overlaysDeviceDetails: false)))
            XCTAssertEqual(stages, [.started, .saved(warning: Self.endedEarly)])
            let saved = try result.get()
            XCTAssertEqual(saved.primaryFileURLs.map(\.path), [1, 2].map {
                "/shots/Pixel-9_2026-12-25_093005_042_0\($0).mp4"
            })
            let more = hasFrame ? " The device frame could not be finished." : ""
            XCTAssertEqual(saved.warning, Self.endedEarly + more)
        }
    }

    // MARK: Emulators

    func testListsAVDsWithTheirLeases() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/avds.json""#)
        let listed = try await tool.virtualDevices(measuresDisk: false).get()
        XCTAssertEqual(try text("arguments"), "avds\n")
        let until = Date(timeIntervalSince1970: 32_472_144_000)
        XCTAssertEqual(listed, [AndroidVirtualDevice(
            name: "Pixel", path: "/home/avd/Pixel.avd",
            lease: .init(state: .leased, holder: .init(purpose: "tests", owner: nil, expiresAt: until), recordFiles: ["/home/devices/leases/Pixel.json"]),
            diskBytes: 4096
        )])
        _ = await tool.virtualDevices(measuresDisk: true)
        XCTAssertEqual(try text("arguments"), "avds\n--storage\n")
    }

    func testShowsTheAndroidVersionAndScreenOfAnAVD() async throws {
        for (level, version) in [("36", "16"), ("36.1", "16"), ("Baklava", nil), ("99", nil), (nil, nil)] as [(String?, String?)] {
            try write(#"""
            echo '{"protocolVersion":1,"ok":true,"data":{"leaseError":{"code":"LEASE_STORE_ERROR","message":"m"},"avds":[{"name":"A","path":"/a","apiLevel":\#(
                level.map { "\"\($0)\"" } ?? "null"),"screen":{"width":1080,"height":2400,"densityDpi":420},"lease":null}]}}'
            """#)
            let avd = try await tool.virtualDevices(measuresDisk: false).get()[0]
            XCTAssertEqual(avd.deviceDetails?.androidVersion, version)
            XCTAssertEqual(avd.deviceDetails?.apiLevel, version == nil ? nil : level)
            XCTAssertEqual(avd.deviceDetails?.screen?.displayText, version == nil ? nil : "1080 × 2400 px · 411 × 914 dp")
            XCTAssertNil(avd.lease)
        }
    }

    func testStartsAnEmulatorAsAsked() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; echo '{"protocolVersion":1,"ok":true,"data":{"avd":"-A","serial":"emulator-5556","started":true,"log":"/log"}}'"#)
        let sdk = AndroidSDK(rootPath: "/my sdk", adbPath: "/my sdk/platform-tools/adb", source: .androidHome)
        let customized = AndroidSDK(rootPath: "/copy", adbPath: "/copy/platform-tools/adb", source: .androidHome)
        for (mode, copy, expected) in [
            (AndroidEmulatorStartMode.quickBoot, nil, "--sdk=/my sdk\n--mode=quick\n--reuse"),
            (.coldBoot, customized, "--sdk=/copy\n--adb=/my sdk/platform-tools/adb\n--mode=cold"),
            (.wipeData, nil, "--sdk=/my sdk\n--mode=wipe"),
        ] {
            let serial = try await tool.startEmulator("-A", mode: mode, sdk: sdk, customized: copy).get()
            XCTAssertEqual(serial, "emulator-5556")
            XCTAssertEqual(try text("arguments"), "emulator\nstart\n\(expected)\n--\n-A\n")
        }
    }

    func testAnEmulatorThatEndedEarlySaysHow() async throws {
        let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/adb", source: .androidHome)
        try write(#"cat "$contract/emulator-start-failed.json"; exit 1"#)
        let ended = await tool.startEmulator("Pixel", mode: .quickBoot, sdk: sdk, customized: nil)
        XCTAssertEqual(ended, .failure(.init(
            code: "EMULATOR_START_FAILED",
            message: "The emulator for Pixel ended before Android was up.\n\nERROR | it cannot run",
            earlyEnd: .init(wasUp: false, needsClearing: true)
        )))
        // It may still run, so this is no end.
        for (code, details) in [("EMULATOR_START_FAILED", #"{"recover":true}"#), ("EMULATOR_BOOT_TIMEOUT", #"{"exited":true}"#)] {
            try write(#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"\#(code)","message":"No.","details":\#(details)}}'; exit 1"#)
            let result = await tool.startEmulator("Pixel", mode: .quickBoot, sdk: sdk, customized: nil)
            XCTAssertEqual(result, .failure(.init(code: code, message: "No.")))
        }
        try write("exit 3")
        let result = await tool.startEmulator("Pixel", mode: .quickBoot, sdk: sdk, customized: nil)
        XCTAssertEqual(result, .failure(.emulatorCommandStopped))
    }

    func testStopsDeletesAndClears() async throws {
        let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/adb", source: .androidHome)
        let answer = #"printf '%s\n' "$@" >"$folder/arguments"; echo '{"protocolVersion":1,"#
        try write(answer + #""ok":true,"data":{}}'"#)
        try await tool.stopEmulator("-S", sdk: sdk).get()
        XCTAssertEqual(try text("arguments"), "emulator\nstop\n--sdk=/sdk\n--\n-S\n")
        try await tool.deleteEmulator("-A", sdk: sdk).get()
        XCTAssertEqual(try text("arguments"), "emulator\ndelete\n--sdk=/sdk\n--\n-A\n")
        try await tool.clearLease(of: "-A", sdk: sdk).get()
        XCTAssertEqual(try text("arguments"), "lease\nrecover\n--sdk=/sdk\n--avd=-A\n")

        // Nothing is left, which is what was wanted.
        try write(answer + #""ok":false,"error":{"code":"LEASE_NOT_FOUND","message":"None."}}'; exit 1"#)
        try await tool.clearLease(of: "A", sdk: sdk).get()
        try write(answer + #""ok":false,"error":{"code":"LEASE_CORRUPT_RECORD","message":"Damaged.","details":{"file":"/r.json"}}}'; exit 1"#)
        guard case .failure(let error) = await tool.clearLease(of: "A", sdk: sdk) else { return XCTFail("It was cleared") }
        XCTAssertEqual(error.message, "A lease record of this emulator is damaged, so ADBuddy cannot tell whether it is in use.\n\n/r.json")
    }

    /// The command uses one message for all of them.
    func testAFailedClearSaysWhy() async throws {
        let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/adb", source: .androidHome)
        try write(#"cat "$contract/lease-not-cleared.json"; exit 1"#)
        guard case .failure(let error) = await tool.clearLease(of: "Pixel", sdk: sdk) else { return XCTFail("It was cleared") }
        XCTAssertEqual(error.code, "LEASE_ENDPOINT_MISMATCH")
        XCTAssertTrue(error.message.contains("another ADB server"), error.message)
        for (code, words) in [
            ("LEASE_HELD", "is using"), ("LEASE_RESERVED", "starting or changing"), ("LEASE_NOT_GONE", "close it"),
            ("LEASE_CORRUPT_RECORD", "in use.\n\n/a.json\n/b.json"), ("LEASE_CONFLICTING_RECORDS", "in use.\n\n/a.json\n/b.json"),
        ] {
            try write(#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"\#(code)","message":"Not all.","details":{"files":["/a.json","/b.json"]}}}'; exit 1"#)
            guard case .failure(let error) = await tool.clearLease(of: "Pixel", sdk: sdk) else { return XCTFail("It was cleared") }
            XCTAssertTrue(error.message.contains(words), error.message)
        }
    }

    func testAFailedClearSaysWhatIsWrongWithADB() async throws {
        let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/adb", source: .androidHome)
        try write(#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"ADB_QUERY_FAILED","message":"Not all.","details":{"files":["/a.json"],"adbServer":"Could not find adb."}}}'; exit 1"#)
        guard case .failure(let error) = await tool.clearLease(of: "Pixel", sdk: sdk) else { return XCTFail("It was cleared") }
        XCTAssertTrue(error.message.hasPrefix("ADBuddy could not find out"), error.message)
        XCTAssertTrue(error.message.hasSuffix("\n\nCould not find adb."), error.message)
    }

    func testAHolderIsShownAsOneShortLine() async throws {
        let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/adb", source: .androidHome)
        let long = String(repeating: "x", count: 5_000)
        try write(#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"LEASE_HELD","message":"Held\u2028now.","details":{"holder":{"owner":{"label":"a\u202e\u000ab\#(long)"}}}}}'; exit 1"#)
        guard case .failure(let error) = await tool.stopEmulator("S", sdk: sdk) else { return XCTFail("It was stopped") }
        XCTAssertTrue(error.message.hasPrefix("Held now.\n\nIn use by: a bxx"), error.message)
        XCTAssertLessThan(error.message.count, 110)
    }

    func testARefusalIsShortPlainText() async throws {
        let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/adb", source: .androidHome)
        let long = String(repeating: "x", count: 5_000)
        try write(#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"EMULATOR_ALREADY_RUNNING","message":"a\u202eb\u0007c\#(long)","details":{"retryable":true}}}'; exit 1"#)
        guard case .failure(let error) = await tool.stopEmulator("S", sdk: sdk) else { return XCTFail("It was stopped") }
        XCTAssertTrue(error.isRetryable)
        XCTAssertTrue(error.message.hasPrefix("a b cxx"))
        XCTAssertEqual(error.message.count, 1_000)
    }

    // MARK: Creating emulators

    func testReadsWhatTheSDKOffers() async throws {
        try write(#"""
        printf '%s\n' "$@" "java=$JAVA_HOME" >"$folder/arguments"
        case "$*" in *profiles*) cat "$contract/emulator-profiles.json";; *) cat "$contract/emulator-images.json";; esac
        """#)
        let sdk = AndroidSDK(rootPath: "/my sdk", adbPath: "/adb", source: .androidHome)
        let tools = EmulatorToolchain(sdk: sdk, javaHome: " /my java ")
        let profiles = try await tool.hardwareProfiles(with: tools).get()
        XCTAssertEqual(try text("arguments"), "emulator\nprofiles\n--sdk=/my sdk\njava=/my java\n")
        XCTAssertEqual(profiles, [
            .init(id: "Galaxy Nexus", name: "Galaxy Nexus"),
            .init(id: "tv_4k", name: "Television (4K)", manufacturer: "Google", tag: "android-tv"),
        ])
        let images = try await tool.systemImages(includingDownloads: true, with: tools).get()
        XCTAssertEqual(try text("arguments"), "emulator\nimages\n--sdk=/my sdk\njava=/my java\n")
        XCTAssertEqual(images, [
            .init(id: "system-images;android-35-ext15;default;x86_64", apiLevel: "35", tag: "default",
                  abi: "x86_64", description: "Plain", installed: true),
            .init(id: "system-images;android-37.2;android-tv;arm64-v8a", apiLevel: "37.2", tag: "android-tv",
                  abi: "arm64-v8a", description: "TV", installed: false),
        ])
        _ = await tool.systemImages(includingDownloads: false, with: tools)
        XCTAssertEqual(try text("arguments"), "emulator\nimages\n--sdk=/my sdk\n--installed\njava=/my java\n")
    }

    func testCreatesAnEmulator() async throws {
        try write(#"printf '%s\n' "$@" "java=$JAVA_HOME" >"$folder/arguments"; echo '{"protocolVersion":1,"ok":true,"data":{}}'"#)
        let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/adb", source: .androidHome)
        let own = ProcessInfo.processInfo.environment["JAVA_HOME"] ?? ""
        let tools = EmulatorToolchain(sdk: sdk, javaHome: "")
        try await tool.installSystemImageAcceptingLicenses("-image", with: tools).get()
        XCTAssertEqual(try text("arguments"), "emulator\ninstall-image\n--sdk=/sdk\n--accept-licenses\n--\n-image\njava=\(own)\n")
        let request = EmulatorCreationRequest(name: "-A", profileID: "tv 4k", imageID: "image", storageGB: 12)
        try await tool.createEmulator(request, with: tools).get()
        XCTAssertEqual(
            try text("arguments"),
            "emulator\ncreate\n--sdk=/sdk\n--image=image\n--profile=tv 4k\n--storage=12G\n--\n-A\njava=\(own)\n"
        )
        try write("exit 3")
        let created = await tool.createEmulator(request, with: tools)
        XCTAssertEqual(created.failure, .emulatorCommandStopped)
        let listed = await tool.hardwareProfiles(with: tools)
        XCTAssertEqual(listed.failure, .noCatalog)
    }

    // MARK: Android Auto

    func testAsksForTheHeadUnitAndTheAppOfADevice() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/head-unit-status.json""#)
        let status = try await tool.headUnitStatus(device: Self.device("-S"), sdk: sdk).get()
        XCTAssertEqual(status, HeadUnitStatus(installed: true, androidAuto: .init(version: "14.2-release", serverRunning: true)))
        XCTAssertEqual(try text("arguments"), "head-unit\nstatus\n--sdk=/my sdk\n--device=-S\n--transport-id=7\n")

        try write(#"printf '%s\n' "$@" >"$folder/arguments"; echo '{"protocolVersion":1,"ok":true,"data":{"installed":false,"executable":null,"androidAuto":null}}'"#)
        let without = try await tool.headUnitStatus(device: nil, sdk: sdk).get()
        XCTAssertEqual(without, HeadUnitStatus(installed: false))
        XCTAssertEqual(try text("arguments"), "head-unit\nstatus\n--sdk=/my sdk\n")

        try write("exit 3")
        let failed = await tool.headUnitStatus(device: nil, sdk: sdk)
        XCTAssertEqual(failed, .failure(.noHeadUnitStatus))
    }

    func testInstallsTheHeadUnitAndOpensAndroidAuto() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; echo "java=$JAVA_HOME" >"$folder/java"; echo '{"protocolVersion":1,"ok":true,"data":{}}'"#)
        try await tool.installHeadUnitAcceptingLicenses(with: .init(sdk: sdk, javaHome: "/my java")).get()
        XCTAssertEqual(try text("arguments"), "head-unit\ninstall\n--sdk=/my sdk\n--accept-licenses\n")
        XCTAssertEqual(try text("java"), "java=/my java\n")
        try await tool.open(.settings, on: Self.device("-S"), sdk: sdk, despiteLease: false).get()
        XCTAssertEqual(try text("arguments"), "head-unit\nopen\nsettings\n--sdk=/my sdk\n--device=-S\n--transport-id=7\n")
        try await tool.open(.store, on: Self.device("S"), sdk: sdk, despiteLease: true).get()
        XCTAssertEqual(try text("arguments"), "head-unit\nopen\nstore\n--sdk=/my sdk\n--device=S\n--transport-id=7\n--ignore-lease\n")
    }

    @MainActor
    func testRunsTheHeadUnitUntilItCloses() async throws {
        for (despiteLease, option) in [(false, ""), (true, "--ignore-lease\n")] {
            try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/head-unit.jsonl""#)
            var starts = 0
            let warning = try await tool.runHeadUnit(device: Self.device("-S"), sdk: sdk, despiteLease: despiteLease) { starts += 1 }.get()
            XCTAssertNil(warning)
            XCTAssertEqual(starts, 1)
            XCTAssertEqual(try text("arguments"), "head-unit\nstart\n--sdk=/my sdk\n--device=-S\n--transport-id=7\n\(option)")
        }
    }

    @MainActor
    func testSaysWhatTheHeadUnitLeftBehind() async throws {
        try write(#"echo '{"protocolVersion":1,"ok":true,"data":{"ended":"closed","warning":{"code":"TUNNEL_LEFT","message":"Port 5000 is still open."}}}'"#)
        let closed = await tool.runHeadUnit(device: Self.device("S"), sdk: sdk, despiteLease: false) {}
        XCTAssertEqual(closed, .success("Port 5000 is still open."))
        try write(#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"HEAD_UNIT_FAILED","message":"It failed.","details":{"output":"no display","warning":"Port 5000 is still open."}}}'; exit 1"#)
        let failed = await tool.runHeadUnit(device: Self.device("S"), sdk: sdk, despiteLease: false) {}
        XCTAssertEqual(failed, .failure(.init(code: "HEAD_UNIT_FAILED", message: "It failed.\n\nPort 5000 is still open.\n\nno display")))
        try write(#"head -n 1 "$contract/head-unit.jsonl"; exit 3"#)
        let died = await tool.runHeadUnit(device: Self.device("S"), sdk: sdk, despiteLease: false) {}
        XCTAssertEqual(died, .failure(.headUnitStopped))
    }

    // MARK: DroidSim

    func testKnowsWhetherDroidSimIsThere() async throws {
        for (answer, expected) in [
            (#"{"protocolVersion":1,"ok":true,"data":{"droidsim":{"available":true,"reason":null}}}"#, true),
            (#"{"protocolVersion":1,"ok":true,"data":{"droidsim":{"available":false,"reason":"No."}}}"#, false),
            (#"{"protocolVersion":1,"ok":true,"data":{}}"#, false),
        ] {
            try write(#"printf '%s\n' "$@" >"$folder/arguments"; echo '\#(answer)'"#)
            let isAvailable = await tool.isDroidSimAvailable()
            XCTAssertEqual(isAvailable, expected, answer)
            XCTAssertEqual(try text("arguments"), "capabilities\n")
        }
    }

    func testListsDroidSimProfiles() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/droidsim-profiles.json""#)
        let profiles = try await tool.droidSimProfiles().get()
        XCTAssertEqual(profiles, ["phone", "tablet", "my own"])
        XCTAssertEqual(try text("arguments"), "droidsim\nprofiles\n")
        try write("exit 3")
        let failed = await tool.droidSimProfiles()
        XCTAssertEqual(failed, .failure(.noDroidSimProfiles))
    }

    @MainActor
    private static func open(
        _ tool: CommandLineTool, _ sdk: AndroidSDK?, profile: String = "my own"
    ) async -> (events: [DroidSimEvent], result: Result<Void, CommandLineToolError>) {
        var events: [DroidSimEvent] = []
        let archive = AndroidPackageArchive(fileURL: URL(fileURLWithPath: "/tmp/My App.apk"))
        let result = await tool.openInDroidSim(archive, profile: profile, sdk: sdk) { events.append($0) }
        return (events, result)
    }

    func testFollowsADroidSimWindowUntilItCloses() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/droidsim.jsonl""#)
        let closed = await Self.open(tool, sdk)
        XCTAssertEqual(closed.events, [.opened(instance: "adbuddy-com.example-tablet")])
        XCTAssertNoThrow(try closed.result.get())
        XCTAssertEqual(try text("arguments"), "droidsim\nopen\n--profile=my own\n--sdk=/my sdk\n--\n/tmp/My App.apk\n")
        _ = await Self.open(tool, nil)
        XCTAssertEqual(try text("arguments"), "droidsim\nopen\n--profile=my own\n--\n/tmp/My App.apk\n")
    }

    func testAWindowThatIsNotListedIsStillFollowed() async throws {
        try write(#"""
        head -n 1 "$contract/droidsim.jsonl"
        echo '{"protocolVersion":1,"event":"warning","error":{"code":"DROIDSIM_FAILED","message":"Port taken.","details":{"step":"adbd"}}}'
        echo '{"protocolVersion":1,"event":"warning","error":{"code":"DROIDSIM_FAILED","message":"Still there.","details":{"step":"leftover"}}}'
        echo '{"protocolVersion":1,"ok":false,"error":{"code":"DROIDSIM_FAILED","message":"The app crashed.","details":{"step":"app","reason":"crashed"}}}'
        exit 1
        """#)
        let crashed = await Self.open(tool, sdk)
        XCTAssertEqual(crashed.events, [
            .opened(instance: "adbuddy-com.example-tablet"),
            .unlisted(.init(code: "DROIDSIM_FAILED", message: "Port taken.")),
            .leftover(.init(code: "DROIDSIM_FAILED", message: "Still there.")),
        ])
        XCTAssertThrowsError(try crashed.result.get()) {
            XCTAssertEqual($0 as? CommandLineToolError, .init(code: "DROIDSIM_FAILED", message: "The app crashed."))
        }
    }

    func testSaysWhyDroidSimOpenedNothing() async throws {
        for (script, message) in [
            (#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"DROIDSIM_ALREADY_OPEN","message":"It is open.","details":{"instance":"i"}}}'"#,
             "It is open.\n\nStop the open window first, or choose another device profile."),
            (#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"DROIDSIM_NOT_SET_UP","message":"Not here."}}'"#,
             "Not here.\n\nSet up DroidSim with ~/.android/bin/android-cli, then try again."),
            ("exit 3", CommandLineToolError.droidSimWindowLost.message),
        ] {
            try write(script)
            let (events, result) = await Self.open(tool, sdk)
            XCTAssertEqual(events, [])
            XCTAssertThrowsError(try result.get()) { XCTAssertEqual($0.localizedDescription, message) }
        }
    }

    func testStopsADroidSimWindow() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/droidsim-stop.json""#)
        try await tool.stopDroidSim(instance: "-x").get()
        XCTAssertEqual(try text("arguments"), "droidsim\nstop\n--\n-x\n")
        try write("exit 3")
        let failed = await tool.stopDroidSim(instance: "x")
        XCTAssertThrowsError(try failed.get()) { XCTAssertEqual($0 as? CommandLineToolError, .droidSimNotStopped) }
    }

    // MARK: Device control

    func testReadsWhatADeviceIs() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/device.json""#)
        let phone = try await tool.details(of: Self.device("-S"), sdk: sdk).get()
        XCTAssertEqual(phone.displayText, "Android 16 / API 36")
        XCTAssertEqual(phone.screen?.displayText, "1080 × 2424 px · 411 × 923 dp")
        XCTAssertEqual(phone.languageIdentifier, "en-AU")
        XCTAssertEqual(phone.displays, [])
        XCTAssertEqual(try text("arguments"), "device\nshow\n--sdk=/my sdk\n--device=-S\n--transport-id=7\n")

        try write(#"cat "$contract/device-foldable.json""#)
        let foldable = try await tool.details(of: Self.device("S"), sdk: sdk).get()
        XCTAssertEqual(foldable.screen?.displayText, "2076 × 2152 px · 852 × 883 dp (display override)")
        XCTAssertEqual(foldable.displays.map(\.id), ["local:0", "local:1"])
        XCTAssertEqual(foldable.displays.last?.screen.displayText, "1080 × 2364 px · 443 × 970 dp")

        try write(#"echo '{"protocolVersion":1,"ok":true,"data":{"androidVersion":"9","apiLevel":28,"language":null,"screen":null,"internalDisplays":[]}}'"#)
        let silent = try await tool.details(of: Self.device("S"), sdk: sdk).get()
        XCTAssertEqual(silent, .init(androidVersion: "9", apiLevel: "28"))
        try write("exit 3")
        let none = await tool.details(of: Self.device("S"), sdk: sdk)
        XCTAssertEqual(none, .failure(.noDeviceDetails))
    }

    func testActsOnApps() async throws {
        try write(#"printf '%s ' "$@" >"$folder/arguments"; cat "$contract/app.json""#)
        let app = AndroidForegroundApplication(packageID: "com.example")
        for (action, words) in [
            (AndroidAppAction.start, "start"), (.forceStop, "stop"), (.restart, "restart"), (.clearData, "clear"),
            (.clearDataAndRestart, "clear --restart"), (.uninstall, "uninstall"),
        ] {
            let result = await tool.perform(action, on: app, device: Self.device("S"), sdk: sdk, despiteLease: false)
            XCTAssertEqual(result, .success(app))
            XCTAssertEqual(try text("arguments"), "app \(words) --sdk=/my sdk --device=S --transport-id=7 -- com.example ")
        }
        _ = await tool.perform(.start, on: app, device: Self.device("S"), sdk: sdk, despiteLease: true)
        XCTAssertEqual(try text("arguments"), "app start --sdk=/my sdk --device=S --transport-id=7 --ignore-lease -- com.example ")
        let front = await tool.foregroundApp(on: Self.device("S"), sdk: sdk)
        XCTAssertEqual(front, .success(app))
        XCTAssertEqual(try text("arguments"), "app current --sdk=/my sdk --device=S --transport-id=7 ")

        try write(#"cat "$contract/app-failed.json"; exit 1"#)
        let failed = await tool.perform(.clearDataAndRestart, on: app, device: Self.device("S"), sdk: sdk, despiteLease: false)
        XCTAssertEqual(failed, .failure(.init(code: "APP_ACTION_FAILED", message: """
        com.example on PHONE1 could not be started.

        Its data was cleared before that.

        No activities found
        """)))
        try write("exit 3")
        let died = await tool.perform(.start, on: app, device: Self.device("S"), sdk: sdk, despiteLease: false)
        XCTAssertEqual(died, .failure(.deviceCommandStopped))
        let unknown = await tool.foregroundApp(on: Self.device("S"), sdk: sdk)
        XCTAssertEqual(unknown, .failure(.noForegroundApp))
    }

    func testAReplacedDeviceIsToBeChosenAgain() async throws {
        try write(#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"DEVICE_REPLACED","message":"S is another device now.","details":{"serial":"S","transportIds":["8"]}}}'; exit 1"#)
        let app = AndroidForegroundApplication(packageID: "com.example")
        let result = await tool.perform(.uninstall, on: app, device: Self.device("S"), sdk: sdk, despiteLease: true)
        XCTAssertEqual(result, .failure(.init(
            code: "DEVICE_REPLACED", message: "S is another device now.\n\nChoose the device again."
        )))
        // An adb that says nothing about connections still works.
        try write(#"printf '%s ' "$@" >"$folder/arguments"; cat "$contract/app.json""#)
        _ = await tool.foregroundApp(on: Self.device("S", transportID: nil), sdk: sdk)
        XCTAssertEqual(try text("arguments"), "app current --sdk=/my sdk --device=S ")
    }

    func testOpensLinks() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/open-link.json""#)
        let link = try XCTUnwrap(AndroidDeepLink(uri: "https://a.example/?x=1&y=2", targetPackageID: "com.a"))
        try await tool.open(link, on: Self.device("S"), sdk: sdk, despiteLease: true).get()
        XCTAssertEqual(
            try text("arguments"),
            "open-link\n--sdk=/my sdk\n--device=S\n--transport-id=7\n--ignore-lease\n--package=com.a\n--\nhttps://a.example/?x=1&y=2\n"
        )
    }

    func testChangesSettings() async throws {
        try write(#"printf '%s ' "$@" >"$folder/arguments"; cat "$contract/device-set.json""#)
        for setting in AndroidDeviceSettingAction.allCases {
            let words = switch setting {
            case .openSystemSettings: "open-settings"
            case .toggleDarkTheme: "set dark-theme toggle"
            case .enableDarkTheme: "set dark-theme on"
            case .enableLightTheme: "set dark-theme off"
            case .enableGestureNavigation: "set navigation gestures"
            case .enableThreeButtonNavigation: "set navigation buttons"
            case .showLayoutBounds: "set layout-bounds on"
            case .hideLayoutBounds: "set layout-bounds off"
            case .showGPURenderingBars: "set gpu-bars on"
            case .hideGPURenderingBars: "set gpu-bars off"
            }
            try await tool.change(setting, on: Self.device("S"), sdk: sdk, despiteLease: false).get()
            XCTAssertEqual(try text("arguments"), "device \(words) --sdk=/my sdk --device=S --transport-id=7 ")
        }
        for (step, advice) in [
            ("read", "\n\nTry changing it in Android Settings."),
            ("unsupported", "\n\nChoose another navigation mode."), ("set", ""),
        ] {
            let error = #"{"code":"DEVICE_SETTING_FAILED","message":"No.","details":{"step":"\#(step)"}}"#
            try write(#"echo '{"protocolVersion":1,"ok":false,"error":\#(error)}'; exit 1"#)
            let result = await tool.change(.toggleDarkTheme, on: Self.device("S"), sdk: sdk, despiteLease: false)
            guard case let .failure(error) = result else { return XCTFail("It should have failed") }
            XCTAssertEqual(error.message, "No.\(advice)")
        }
        try write(#"cat "$contract/device-set-failed.json"; exit 1"#)
        let failed = await tool.change(.showLayoutBounds, on: Self.device("S"), sdk: sdk, despiteLease: false)
        guard case let .failure(error) = failed else { return XCTFail("It should have failed") }
        XCTAssertEqual(error, CommandLineToolError(
            code: "DEVICE_SETTING_FAILED",
            message: "The setting is saved, but running apps were not told. Restart an app to see it there."
        ))
    }

    // MARK: Logcat

    @MainActor
    private func follow(package: String? = nil) async -> ([LogcatEvent], CommandLineToolError) {
        var events: [LogcatEvent] = []
        let failure = await tool.followLogcat(of: Self.device("PHONE1"), sdk: sdk, package: package) { events.append($0) }
        return (events, failure)
    }

    @MainActor
    func testFollowsALog() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/logcat-follow.jsonl""#)
        let (events, failure) = await follow(package: "com.example")

        func entry(_ message: String, _ micros: Double) -> LogcatEvent {
            .entries([LogcatEntry(
                timestamp: Date(timeIntervalSince1970: 1_798_092_187 + micros / 1_000_000), priority: .info,
                processID: 4711, threadID: 4730, applicationID: "com.example", tag: "Tag", message: message
            )])
        }
        XCTAssertEqual(events, [
            .connected(isInstalled: true), entry("0", 0), .disconnected, .connected(isInstalled: true),
            .entries([LogcatEntry(gap: "Entries may be missing here. The device no longer has them.")]), entry("2", 2_000),
        ])
        XCTAssertEqual(failure, .logcatStopped)
        XCTAssertEqual(
            try text("arguments"),
            "logcat\n--follow\n--lines=5000\n--sdk=/my sdk\n--device=PHONE1\n--transport-id=7\n--package=com.example\n"
        )
    }

    @MainActor
    func testSaysWhyALogEnded() async throws {
        try write(#"cat "$contract/logcat-failed.json"; exit 1"#)
        var (events, failure) = await follow()
        XCTAssertEqual(events, [])
        XCTAssertEqual(failure.code, "LOGCAT_FAILED")
        XCTAssertTrue(failure.message.contains("read: unexpected EOF!"), failure.message)

        try write("exit 3")
        (events, failure) = await follow()
        XCTAssertEqual(failure, .logcatStopped)
        try FileManager.default.removeItem(at: program)
        (events, failure) = await follow()
        XCTAssertEqual(failure, .missing)
    }

    @MainActor
    func testSaysWhatIsMissingInALog() async throws {
        try write(#"""
        for gap in '"slowReader","count":1' '"slowReader","count":3' '"clockChanged","count":null' '"restarted","count":null' '"new"'; do
          echo '{"protocolVersion":1,"event":"gap","data":{"reason":'"$gap"'}}'
        done
        echo '{"protocolVersion":1,"event":"new","data":{}}'
        """#)
        let texts = await follow().0.map { event -> String in
            guard case let .entries(entries) = event, entries.count == 1, entries[0].isGap else { return "\(event)" }
            return entries[0].message
        }
        XCTAssertEqual(texts, [
            "1 entry is missing here. This Mac was too busy.", "3 entries are missing here. This Mac was too busy.",
            "Entries may be missing here. The device's clock was set back.",
            "Android was restarted. The end of its earlier log is missing.", "Entries may be missing here.",
        ])
    }

    func testARowForEveryLineOfAMessage() throws {
        XCTAssertEqual(LogcatEntriesLine.lines("one"), ["one"])
        XCTAssertEqual(LogcatEntriesLine.lines(""), [""])
        XCTAssertEqual(LogcatEntriesLine.lines("\n\n"), [""])
        XCTAssertEqual(LogcatEntriesLine.lines("a\n\tat b\r\n\nc\n"), ["a", "\tat b", "", "c"])
        XCTAssertEqual(LogcatEntriesLine.lines("\u{1B}[31mred \u{202E}back 👩‍💻"), [" [31mred  back 👩‍💻"])

        let line = #"{"protocolVersion":1,"event":"entries","data":{"entries":[{"level":"F","message":"a\nb","package":null,"pid":1,"#
            + #""tag":"DEBUG","tid":2,"time":"2024-02-29T23:59:59.999999Z","uid":0}]}}"#
        let entries = try JSONDecoder().decode(LogcatEntriesLine.self, from: Data(line.utf8)).entries
        XCTAssertEqual(entries.map(\.message), ["a", "b"])
        XCTAssertEqual(entries.map(\.priority), [.assert, .assert])
        XCTAssertEqual(entries[0].timestamp.timeIntervalSince1970, 1_709_251_199.999999, accuracy: 0.000_001)
        XCTAssertNil(entries[0].applicationID)
        for wrong in ["", "2024-02-29T23:59:59Z", "2024-02-29T23:59:59.99999xZ", "2024-02-29T23:59:59.999999é"] {
            XCTAssertNil(LogcatEntriesLine.date(wrong), wrong)
        }
    }

    /// The command counts what a busy app misses, so nothing may pile up on the way.
    @MainActor
    func testABusyAppHoldsUpTheCommand() async throws {
        try write(#"""
        i=0
        while [ $i -lt 400 ]; do
          i=$((i + 1))
          printf '{"protocolVersion":1,"event":"entries","data":{"entries":[{"level":"I","message":"%01000d","package":null,"pid":1,"tag":"T","tid":1,"time":"2026-12-24T06:03:07.000000Z","uid":1}]}}\n' $i
          echo $i >"$folder/written"
        done
        """#)
        var count = 0
        var written = 0
        let folder = folder!
        _ = await tool.followLogcat(of: Self.device("PHONE1"), sdk: sdk, package: nil) { _ in
            count += 1
            guard count == 1 else { return }
            Thread.sleep(forTimeInterval: 1.5)
            written = (try? String(contentsOf: folder.appendingPathComponent("written"), encoding: .utf8))
                .flatMap { Int($0.trimmingCharacters(in: .whitespacesAndNewlines)) } ?? 0
        }
        XCTAssertEqual(count, 400)
        // What fits in the pipe, and what was read with the first line.
        XCTAssertGreaterThan(written, 0)
        XCTAssertLessThan(written, 200)
    }

    @MainActor
    func testClosingALogEndsTheCommand() async throws {
        try write(#"""
        echo '{"protocolVersion":1,"event":"connected","data":{"packageInstalled":null}}'
        cat >/dev/null; echo done >"$folder/ended"
        """#)
        let (tool, sdk) = (tool, sdk)
        let connected = expectation(description: "It is connected")
        let task = Task { @MainActor in
            await tool.followLogcat(of: Self.device("PHONE1"), sdk: sdk, package: nil) { _ in connected.fulfill() }
        }
        await fulfillment(of: [connected], timeout: 10)
        task.cancel()
        _ = await task.value
        let ended = folder.appendingPathComponent("ended").path
        for _ in 0..<500 where !FileManager.default.fileExists(atPath: ended) {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: ended))
    }

    func testInstallsAPKs() async throws {
        let archive = AndroidPackageArchive(fileURL: URL(fileURLWithPath: "/my apps/a.apk"))
        for (opens, options) in [(true, "--open\n"), (false, "")] {
            try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/install.json""#)
            let result = await tool.install(archive, on: Self.device("-S"), sdk: sdk, opensApp: opens, despiteLease: false)
            XCTAssertEqual(result, .success(.opened))
            XCTAssertEqual(try text("arguments"), "install\n--sdk=/my sdk\n--device=-S\n--transport-id=7\n\(options)--\n/my apps/a.apk\n")
        }
        for (script, expected) in [
            (#"echo '{"protocolVersion":1,"ok":true,"data":{"file":"/a.apk","open":null}}'"#, Result.success(InstalledPackage.installed)),
            (
                #"echo '{"protocolVersion":1,"ok":true,"data":{"file":"/a.apk","open":{"opened":null,"code":"TIMEOUT","message":"Installed. It may be open."}}}'"#,
                .success(.notOpened("Installed. It may be open."))
            ),
            (#"cat "$contract/install-not-opened.json""#, .success(.notOpened(
                "Installed, but not opened. Android could not open com.example.\n\nError: Activity class does not exist."
            ))),
            (#"cat "$contract/install-failed.json"; exit 1"#, .failure(CommandLineToolError(code: "INSTALL_FAILED", message: """
            PHONE1 refused the app: INSTALL_FAILED_VERSION_DOWNGRADE.

            Performing Streamed Install

            adb: failed to install /work/a.apk: Failure [INSTALL_FAILED_VERSION_DOWNGRADE: Downgrade detected]
            """))),
            ("exit 3", .failure(.deviceCommandStopped)),
        ] {
            try write(script)
            let result = await tool.install(archive, on: Self.device("S"), sdk: sdk, opensApp: true, despiteLease: false)
            XCTAssertEqual(result, expected, script)
        }
    }

    // MARK: Capture settings

    func testReadsAndChangesTheCaptureSettings() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; head -n 1 "$contract/settings.jsonl""#)
        let usual = try await tool.captureSettings().get()
        XCTAssertEqual(usual, CaptureSettings())
        XCTAssertEqual(try text("arguments"), "settings\n")

        try write(#"printf '%s\n' "$@" >"$folder/arguments"; tail -n 1 "$contract/settings.jsonl""#)
        let changed = try await tool.changeCaptureSettings(["--recording-scale=50"]).get()
        XCTAssertEqual(try text("arguments"), "settings\nset\n--recording-scale=50\n")
        XCTAssertEqual(changed.changes(from: usual), ["--folder=/shots", "--screenshot-frame=on", "--recording-scale=50"])
    }

    func testCaptureSettingsThatCannotBeReadSayWhy() async throws {
        for (script, message) in [
            (#"echo '{"protocolVersion":1,"ok":false,"error":{"code":"SETTINGS_UNREADABLE","message":"It is damaged."}}'; exit 1"#, "It is damaged."),
            ("exit 3", CommandLineToolError.noSettings.message),
        ] {
            try write(script)
            guard case let .failure(error) = await tool.captureSettings() else { return XCTFail(message) }
            XCTAssertEqual(error.message, message)
        }
    }

    func testEveryCaptureSettingHasItsOption() {
        var settings = CaptureSettings()
        settings.folder = "/my shots"
        settings.screenshot = .init(frame: true, keepOriginal: true, halfSize: true, label: true)
        settings.recording = .init(bitRate: 20, scale: 25, showTaps: true, frame: true)
        XCTAssertEqual(settings.changes(from: .init()), [
            "--folder=/my shots", "--screenshot-frame=on", "--screenshot-keep-original=on",
            "--screenshot-half-size=on", "--screenshot-label=on", "--recording-bit-rate=20",
            "--recording-scale=25", "--recording-show-taps=on", "--recording-frame=on",
        ])
        XCTAssertEqual(CaptureSettings().changes(from: settings).prefix(2), ["--folder=default", "--screenshot-frame=off"])
        XCTAssertEqual(settings.changes(from: settings), [])
    }

    /// Finder does not show the folder it is in.
    func testSaysWhereAClipIsThatCouldNotBeMoved() async throws {
        try write(#"""
        echo '{"protocolVersion":1,"ok":true,"data":{"clips":[{"output":"/shots/.hidden/1.mp4"}],"warnings":[
        {"code":"CLIP_NOT_MOVED","message":"It stays here.","file":"/shots/.hidden/1.mp4"},
        {"code":"FRAME_FAILED","message":"No frame.","file":"/shots/.hidden/1.mp4"}]}}' | tr -d '\n'; echo
        """#)
        let saved = try await Self.record(tool, request()).result.get()
        XCTAssertEqual(saved.warning, "/shots/.hidden/1.mp4: It stays here. 1.mp4: No frame.")
    }

    /// Nothing that was recorded is lost by stopping.
    func testStoppingClosesTheInputAndWaitsForTheFrames() async throws {
        try write(#"""
        head -n 1 "$contract/record.jsonl"; echo yes >"$folder/started"
        cat >/dev/null; sleep 0.3; tail -n 2 "$contract/record.jsonl"
        """#)
        let tool = tool
        let request = request()
        let recording = Task { await CommandLineToolTests.record(tool, request) }
        try await wait(for: "started")
        recording.cancel()
        let (stages, result) = await recording.value
        XCTAssertEqual(stages, [.started, .saved(warning: Self.endedEarly)])
        XCTAssertEqual(try result.get().clips.count, 2)
    }

    // MARK: Helpers

    private static let contract = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent() // ADBuddyTests
        .appendingPathComponent("../../../../crates/cli/tests/fixtures/contract").standardizedFileURL

    private static let contractDevices = [
        AndroidDevice(
            serial: "PHONE1", displayName: "Pixel 9", connectionState: .connected, kind: .physical,
            model: "Pixel_9", product: "p", deviceCodeName: "d", transportID: "1"
        ),
        AndroidDevice(
            serial: "PHONE2", displayName: "PHONE2", connectionState: .unauthorized, kind: .physical,
            model: nil, product: nil, deviceCodeName: nil, transportID: "2"
        ),
        AndroidDevice(
            serial: "emulator-5554", displayName: "Tablet", connectionState: .connected, kind: .emulator,
            model: "sdk_gphone64", product: "s", deviceCodeName: "emu64a", transportID: "3",
            avd: RunningAVD(name: "Tablet", path: "/avds/Tablet.avd")
        ),
        AndroidDevice(
            serial: "emulator-5556", displayName: "emulator-5556", connectionState: .offline, kind: .emulator,
            model: nil, product: nil, deviceCodeName: nil, transportID: "4"
        ),
        AndroidDevice(
            serial: "emulator-5560", displayName: "com.example-tablet", connectionState: .connected, kind: .droidSim,
            model: "droidsim", product: "x", deviceCodeName: "droidsim", transportID: "5",
            droidSimInstance: "adbuddy-com.example-tablet"
        ),
    ]

    /// Stands in for the command.
    private func write(_ script: String) throws {
        let text = "#!/bin/sh\nfolder='\(folder.path)'\ncontract='\(Self.contract.path)'\n\(script)\n"
        try text.write(to: program, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: program.path)
    }

    private func text(_ name: String) throws -> String {
        try String(contentsOf: folder.appendingPathComponent(name), encoding: .utf8)
    }

    private func list() async throws -> DeviceListResult {
        let lists = await collect(tool.deviceUpdates(sdk: sdk))
        return try XCTUnwrap(lists.first)
    }

    private func collect(_ updates: AsyncStream<DeviceListResult>) async -> [DeviceListResult] {
        var all: [DeviceListResult] = []
        for await update in updates { all.append(update) }
        return all
    }

    private func wait(for name: String) async throws {
        for _ in 0..<1000 where (try? text(name).isEmpty) ?? true {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertFalse(try text(name).isEmpty)
    }
}

private extension Result {
    var failure: Failure? {
        if case .failure(let error) = self { return error }
        return nil
    }
}
