import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

final class DroidSimServiceTests: XCTestCase {
    private let cli = "/home/.android/bin/android-cli"
    private let instance = "adbuddy-com.example-tablet"
    private let archive = AndroidPackageArchive(fileURL: URL(fileURLWithPath: "/tmp/My App.apk"))

    // MARK: Locator

    func testFindsInstalledDroidSimOnAppleSilicon() {
        XCTAssertEqual(locator().commandLinePath(), cli)
    }

    func testHidesDroidSimWhenAnyRequirementIsMissing() {
        XCTAssertNil(locator(isAppleSilicon: false).commandLinePath())
        XCTAssertNil(locator(executables: ["/home/.android/cli/packs/1.1/apksim/bin/apksim"]).commandLinePath())
        XCTAssertNil(locator(executables: [cli]).commandLinePath())
    }

    // MARK: Opening

    func testOpensAppWindowAndItsADBEndpointWithFixedArguments() async {
        let runner = DroidSimProcessRunner(["ctl": .status(3)])
        let launcher = DroidSimLauncher()

        let result = await open(runner: runner, launcher: launcher)

        XCTAssertEqual(result, .success)
        XCTAssertEqual(launcher.launches.map(\.arguments), [
            ["apksim", "--", "/tmp/My App.apk", "--profile", "tablet", "--instance", instance, "--window"],
            ["apksim", "--", "adbd", "--instance", instance, "--port", "5585"],
        ])
        XCTAssertEqual(Set(launcher.launches.map(\.executablePath)), [cli])
        XCTAssertTrue(launcher.launches.allSatisfy { $0.environment?["ANDROID_CLI_APKSIM"] == "1" })
        XCTAssertTrue(launcher.launches.allSatisfy { ($0.environment?.count ?? 0) > 1 }, "Keeps the inherited environment")
    }

    func testRefusesToOpenASecondWindowOnTheSameInstance() async {
        let launcher = DroidSimLauncher()

        let result = await open(runner: DroidSimProcessRunner([:]), launcher: launcher)

        XCTAssertEqual(result, .failure(.alreadyOpen))
        XCTAssertTrue(launcher.launches.isEmpty)
    }

    func testReportsWhyTheAppExited() {
        XCTAssertNil(DroidSimService.appFailure(exitStatus: 0, standardError: "noise"))
        XCTAssertEqual(
            DroidSimService.appFailure(exitStatus: 2, standardError: "12-22 log line\ndroidsim: bad.apk: not an APK\n"),
            .openFailed("bad.apk: not an APK")
        )
        XCTAssertEqual(DroidSimService.appFailure(exitStatus: 1, standardError: "log"), .openFailed("The app crashed."))
        XCTAssertEqual(
            DroidSimService.appFailure(exitStatus: 9, standardError: ""),
            .openFailed("DroidSim exited with status 9.")
        )
    }

    func testUnitsTakePortsFromTheEndEmulatorsUseLast() {
        XCTAssertEqual(DroidSimPort.firstAvailable(excluding: nil, isFree: { _ in true }), 5585)
        XCTAssertEqual(DroidSimPort.firstAvailable(excluding: 5585, isFree: { _ in true }), 5583)
        XCTAssertEqual(DroidSimPort.firstAvailable(excluding: nil, isFree: { $0 != 5584 }), 5583)
        XCTAssertNil(DroidSimPort.firstAvailable(excluding: nil, isFree: { _ in false }))
    }

    // MARK: Stopping

    func testStopQuitsTheAppThenOnlyItsOwnEndpoint() async {
        let runner = DroidSimProcessRunner(["-axo": .output(processList)])
        let terminated = TerminatedProcesses()

        let result = await service(runner: runner, terminated: terminated).stop(instance: instance)

        XCTAssertEqual(result, .success)
        XCTAssertEqual(terminated.identifiers, [202])
        let calls = await runner.calls
        XCTAssertEqual(calls, [
            [cli, "apksim", "--", "ctl", instance, "quit"],
            ["/bin/ps", "-axo", "pid=,command="],
        ])
    }

    func testStopStillEndsTheEndpointWhenTheAppHasAlreadyExited() async {
        let runner = DroidSimProcessRunner(["ctl": .status(3), "-axo": .output(processList)])
        let terminated = TerminatedProcesses()

        let result = await service(runner: runner, terminated: terminated).stop(instance: instance)

        XCTAssertEqual(result, .success)
        XCTAssertEqual(terminated.identifiers, [202])
    }

    func testFailedQuitLeavesTheEndpointListed() async {
        let runner = DroidSimProcessRunner(["ctl": .status(1), "-axo": .output(processList)])
        let terminated = TerminatedProcesses()

        let result = await service(runner: runner, terminated: terminated).stop(instance: instance)

        XCTAssertEqual(result, .failure(.stopFailed("DroidSim exited with status 1.")))
        XCTAssertTrue(terminated.identifiers.isEmpty)
    }

    // MARK: Names and profiles

    func testInstanceNamesAreValidAndDistinctPerProfile() {
        XCTAssertEqual(DroidSimInstanceName.make(app: "com.example", profile: "tablet"), instance)
        XCTAssertEqual(DroidSimInstanceName.make(app: "my app (1)", profile: "phone"), "adbuddy-my-app--1--phone")
        let long = DroidSimInstanceName.make(app: String(repeating: "a", count: 90) + ".end", profile: "phone-small")
        XCTAssertEqual(long.count, 64)
        XCTAssertTrue(long.hasSuffix(".end-phone-small"))
        XCTAssertEqual(DroidSimInstanceName.displayName(for: instance), "com.example-tablet")
        XCTAssertEqual(DroidSimInstanceName.displayName(for: "iso"), "iso")
    }

    func testNamesTheInstanceAfterThePackageOrElseTheFile() async {
        let service = service(runner: DroidSimProcessRunner([
            "dump": .output("package: name='com.example' versionCode='1'\n"),
        ]))

        let packageName = await service.instanceName(for: archive, profile: "tablet", aapt2Path: "/aapt2")
        let fileName = await service.instanceName(for: archive, profile: "tablet", aapt2Path: nil)

        XCTAssertEqual(packageName, instance)
        XCTAssertEqual(fileName, "adbuddy-My-App-tablet")
    }

    func testListsProfilesAndFallsBackToPhone() async {
        let listed = await service(runner: DroidSimProcessRunner(["profiles": .output("phone\nmine\n")])).profiles()
        let fallback = await service(runner: DroidSimProcessRunner(["profiles": .status(2)])).profiles()

        XCTAssertEqual(listed, ["phone", "mine"])
        XCTAssertEqual(fallback, ["phone"])
    }

    // MARK: Device list and actions

    func testListsUnitsAsTheirOwnKindWithoutUsingTheEmulatorConsole() async throws {
        let runner = DroidSimProcessRunner([
            "devices": .output("""
            List of devices attached
            emulator-5560 device product:droidsim_x86_64 model:droidsim device:droidsim transport_id:56
            """),
            "-s": .output(instance + "\n"),
        ])

        guard case .success(let devices) = await ADBClient(adbPath: "/adb", processRunner: runner).listDevices() else {
            return XCTFail("Expected devices")
        }

        let device = try XCTUnwrap(devices.first)
        XCTAssertEqual(device.kind, .droidSim)
        XCTAssertEqual(device.droidSimInstance, instance)
        XCTAssertEqual(device.displayName, "com.example-tablet")
        XCTAssertFalse(device.supportsSystemActions)
        let calls = await runner.calls
        XCTAssertEqual(calls, [
            ["/adb", "devices", "-l"],
            ["/adb", "-s", "emulator-5560", "shell", "getprop", "ro.droidsim.instance"],
        ])
    }

    func testUnitWithoutAnInstanceFallsBackToItsSerial() async throws {
        let runner = DroidSimProcessRunner([
            "devices": .output("List of devices attached\nemulator-5560 device device:droidsim\n"),
            "-s": .output("\n"),
        ])

        guard case .success(let devices) = await ADBClient(adbPath: "/adb", processRunner: runner).listDevices() else {
            return XCTFail("Expected devices")
        }

        XCTAssertEqual(devices.first?.displayName, "emulator-5560")
        XCTAssertNil(devices.first?.droidSimInstance)
    }

    func testDetailsUseDroidSimsLiveScreenInsteadOfADBs() async {
        let runner = DroidSimProcessRunner([
            "ctl": .output(#"{"width": 2560, "height": 1600, "rotation": 0, "densityDpi": 320, "scale": null}"#),
        ])
        let adb = DroidSimProcessRunner(["-s": .output("17\n")])

        let details = await AndroidDeviceDetailsService(
            adbPath: "/adb", processRunner: adb, droidSim: service(runner: runner)
        ).details(for: unit(instance: instance), includesExtendedDetails: true)

        XCTAssertEqual(details?.screen?.displayText, "2560 × 1600 px · 1280 × 800 dp")
        XCTAssertNil(details?.languageIdentifier)
        let calls = await runner.calls
        XCTAssertEqual(calls, [[cli, "apksim", "--", "ctl", instance, "display"]])
        let adbCalls = await adb.calls
        XCTAssertEqual(adbCalls.map(\.last), ["ro.build.version.release", "ro.build.version.sdk"])
    }

    func testDetailsStillShowTheVersionBeforeTheAppHasAScreen() async {
        let details = await AndroidDeviceDetailsService(
            adbPath: "/adb", processRunner: DroidSimProcessRunner(["-s": .output("17\n")]),
            droidSim: service(runner: DroidSimProcessRunner(["ctl": .status(3)]))
        ).details(for: unit(instance: instance), includesExtendedDetails: true)

        XCTAssertEqual(details?.androidVersion, "17")
        XCTAssertNil(details?.screen)
    }

    func testScreenshotUsesDroidSimInsteadOfScreencap() async {
        let runner = DroidSimProcessRunner(["screenshot": .status(3)])
        let adb = DroidSimProcessRunner([:])

        let result = await ScreenshotService(
            adbPath: "/adb",
            processRunner: adb,
            droidSim: service(runner: runner)
        ).capture(device: unit(instance: instance), destination: URL(fileURLWithPath: "/tmp"))

        XCTAssertEqual(result, .failure(.droidSimFailed("No app is running in this DroidSim window.")))
        let calls = await runner.calls
        XCTAssertEqual(calls, [[cli, "apksim", "--", "screenshot", "--instance", instance, "-"]])
        let adbCalls = await adb.calls
        XCTAssertTrue(adbCalls.isEmpty)
    }

    func testScreenshotWithoutDroidSimFailsClearly() async {
        let result = await ScreenshotService(adbPath: "/adb", processRunner: DroidSimProcessRunner([:]))
            .capture(device: unit(instance: instance), destination: URL(fileURLWithPath: "/tmp"))

        XCTAssertEqual(result, .failure(.droidSimUnavailable))
    }

    // MARK: Store

    @MainActor
    func testStoreReleasesTheInstanceOnceTheAppExits() async throws {
        let runner = DroidSimProcessRunner(["ctl": .status(3)])
        let launcher = DroidSimLauncher()
        let store = store(runner: runner, launcher: launcher)
        let file = try temporaryAPK()

        await store.open(AndroidPackageArchive(fileURL: file), profile: "phone", sdk: nil)
        XCTAssertEqual(store.feedback, .openRequested(file.lastPathComponent))
        XCTAssertEqual(store.opening?.state, .opened)

        await store.open(AndroidPackageArchive(fileURL: file), profile: "phone", sdk: nil)
        XCTAssertEqual(store.feedback, .failure(.alreadyOpen))
        XCTAssertEqual(launcher.launches.count, 2)

        launcher.launches[0].onExit?(2, "droidsim: minSdk too high\n")
        for _ in 0..<200 where store.feedback != .failure(.openFailed("minSdk too high")) {
            try await Task.sleep(for: .milliseconds(5))
        }
        XCTAssertEqual(store.feedback, .failure(.openFailed("minSdk too high")))
        XCTAssertEqual(store.opening?.state, .failed("minSdk too high"))

        await store.open(AndroidPackageArchive(fileURL: file), profile: "phone", sdk: nil)
        XCTAssertEqual(launcher.launches.count, 4)
    }

    @MainActor
    func testStoreCanRetryAnInstanceThatWasOpenBeforeADBuddyStarted() async throws {
        let runner = DroidSimProcessRunner([:])
        let launcher = DroidSimLauncher()
        let store = store(runner: runner, launcher: launcher)
        let file = try temporaryAPK()

        await store.open(AndroidPackageArchive(fileURL: file), profile: "phone", sdk: nil)
        XCTAssertEqual(store.feedback, .failure(.alreadyOpen))

        await runner.respond(to: "ctl", with: .status(3))
        await store.open(AndroidPackageArchive(fileURL: file), profile: "phone", sdk: nil)
        XCTAssertEqual(launcher.launches.count, 2)
    }

    // MARK: Helpers

    private let processList = """
      201 /home/.android/bin/android-cli apksim -- adbd --instance adbuddy-com.example-tablet
      202 /home/.android/cli/packs/1.1/apksim/bin/apksim adbd --instance adbuddy-com.example-tablet
      203 /home/.android/cli/packs/1.1/apksim/bin/apksim adbd --instance adbuddy-com.example-tablet-2
      204 /home/.android/cli/packs/1.1/apksim/bin/apksim adbd
      205 /home/.android/cli/packs/1.1/apksim/bin/apksim ctl adbuddy-com.example-tablet ping
    """

    private func locator(
        isAppleSilicon: Bool = true,
        executables: Set<String> = [
            "/home/.android/bin/android-cli", "/home/.android/cli/packs/1.1/apksim/bin/apksim",
        ]
    ) -> DroidSimLocator {
        DroidSimLocator(
            homeDirectory: "/home",
            isAppleSilicon: isAppleSilicon,
            directoryContents: { $0 == "/home/.android/cli/packs" ? ["1.1"] : [] },
            isExecutable: { executables.contains($0) }
        )
    }

    private func service(
        runner: DroidSimProcessRunner,
        launcher: DroidSimLauncher = DroidSimLauncher(),
        terminated: TerminatedProcesses = TerminatedProcesses()
    ) -> DroidSimService {
        DroidSimService(
            commandLinePath: cli,
            processRunner: runner,
            applicationLauncher: launcher,
            nextPort: { 5585 },
            terminate: { terminated.append($0) }
        )
    }

    private func open(runner: DroidSimProcessRunner, launcher: DroidSimLauncher) async -> DroidSimResult {
        await service(runner: runner, launcher: launcher).open(
            archive, profile: "tablet", instance: instance, onAppExit: { _ in }, onEndpointFailure: { _ in }
        )
    }

    @MainActor
    private func store(runner: DroidSimProcessRunner, launcher: DroidSimLauncher) -> DroidSimStore {
        let service = service(runner: runner, launcher: launcher)
        return DroidSimStore(locator: locator(), makeService: { _ in service })
    }

    private func temporaryAPK() throws -> URL {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID().uuidString).apk")
        try Data("apk".utf8).write(to: url)
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    private func unit(instance: String) -> AndroidDevice {
        AndroidDevice(
            serial: "emulator-5560", displayName: "unit", connectionState: .connected, kind: .droidSim,
            model: nil, product: nil, deviceCodeName: nil, transportID: nil, droidSimInstance: instance
        )
    }
}

private enum DroidSimResponse {
    case status(Int32)
    case output(String)
}

/// Answers by subcommand, and succeeds with no output for anything else.
private actor DroidSimProcessRunner: ProcessRunning {
    private var responses: [String: DroidSimResponse]
    private(set) var calls: [[String]] = []

    init(_ responses: [String: DroidSimResponse]) {
        self.responses = responses
    }

    func respond(to command: String, with response: DroidSimResponse) {
        responses[command] = response
    }

    func run(executablePath: String, arguments: [String]) async -> ProcessResult {
        calls.append([executablePath] + arguments)
        let command = arguments.first == "apksim" ? arguments[2] : arguments[0]
        var output = ""
        var status: Int32 = 0
        switch responses[command] {
        case .status(let value): status = value
        case .output(let value): output = value
        case nil: break
        }
        return ProcessResult(
            standardOutput: Data(output.utf8), standardError: Data(), exitStatus: status,
            durationMilliseconds: 0, failureDescription: nil, wasCancelled: false
        )
    }
}

private final class DroidSimLauncher: ApplicationProcessLaunching, @unchecked Sendable {
    struct Launch {
        let executablePath: String
        let arguments: [String]
        let environment: [String: String]?
        let onExit: ApplicationProcessExitHandler?
    }

    private(set) var launches: [Launch] = []

    func launch(
        executablePath: String,
        arguments: [String],
        environment: [String: String]?,
        onExit: ApplicationProcessExitHandler?
    ) throws {
        launches.append(Launch(
            executablePath: executablePath, arguments: arguments, environment: environment, onExit: onExit
        ))
    }
}

private final class TerminatedProcesses: @unchecked Sendable {
    private(set) var identifiers: [Int32] = []

    func append(_ identifier: Int32) -> Bool {
        identifiers.append(identifier)
        return true
    }
}
