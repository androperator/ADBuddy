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

    // MARK: One list

    func testReadsEveryKindOfDevice() async throws {
        try write(#"printf '%s\n' "$@" >"$folder/arguments"; cat "$contract/devices.json""#)

        let devices = try await tool.devices(sdk: sdk).get()

        XCTAssertEqual(devices, Self.contractDevices)
        XCTAssertEqual(devices.map(\.isUsable), [true, false, true, false, true])
        XCTAssertEqual(devices.map(\.supportsSystemActions), [true, false, true, false, false])
        XCTAssertEqual(try text("arguments"), "devices\n--sdk\n/my sdk\n")
    }

    func testAFailureKeepsWhatADBSaid() async throws {
        try write(#"cat "$contract/devices-failed.json"; exit 1"#)
        let result = await tool.devices(sdk: sdk)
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
            let result = await tool.devices(sdk: sdk)
            XCTAssertEqual(result, .failure(expected), script)
            let updates = await collect(tool.deviceUpdates(sdk: sdk))
            XCTAssertEqual(updates, [.failure(expected)], script)
        }
        try write(#"echo '{"protocolVersion":1,"ok":true,"data":{}}'"#)
        let result = await tool.devices(sdk: sdk)
        XCTAssertEqual(result, .failure(.stopped))
    }

    func testUnknownFieldsKindsAndStatesAreAccepted() async throws {
        try write(#"""
        echo '{"protocolVersion":1,"ok":true,"new":1,"data":{"devices":[{"serial":"X","adbState":"dancing","state":"new",
        "kind":"toaster","name":"Toaster","model":null,"product":null,"device":null,"transportId":null,"avd":null,"droidsim":null}]}}'
        """#)
        let device = try await tool.devices(sdk: sdk).get().first
        XCTAssertEqual(device?.kind, .physical)
        XCTAssertEqual(device?.connectionState, .unknown("dancing"))
    }

    func testAMissingProgramSaysHowToRepairTheApp() async {
        let result = await tool.devices(sdk: sdk)
        XCTAssertEqual(result, .failure(.missing))
        let updates = await collect(tool.deviceUpdates(sdk: sdk))
        XCTAssertEqual(updates, [.failure(.missing)])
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
        let launched = folder.appendingPathComponent("launched")
        try ApplicationProcessLauncher().launch(
            executablePath: "/bin/sh", arguments: ["-c", "echo $$ >'\(launched.path)'; exec sleep 60"],
            environment: nil, onExit: nil
        )
        try await wait(for: "launched")
        let pid = try XCTUnwrap(Int32(text("launched").trimmingCharacters(in: .newlines)))
        defer { kill(pid, SIGTERM) }
        XCTAssertFalse(FileManager.default.fileExists(atPath: folder.appendingPathComponent("ended").path))

        reading.cancel()
        try await wait(for: "ended")
        XCTAssertTrue(other.isRunning)
        XCTAssertEqual(kill(pid, 0), 0)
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
