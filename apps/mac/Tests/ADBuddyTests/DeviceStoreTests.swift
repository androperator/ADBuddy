import Foundation
import Observation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class DeviceStoreTests: XCTestCase {
    func testShowsEveryUpdateOfTheDeviceList() async {
        let list = TestDeviceList()
        let store = makeDeviceStore(deviceList: list)
        store.start()
        await wait(for: "a request") { list.requests.count == 1 }
        XCTAssertEqual(store.status, .loading)

        list.send(.success([.phone(), .emulator(avd: "Tablet")]))
        await wait(for: "two devices") { store.devices.map(\.displayName) == ["Pixel 9", "Tablet"] }
        XCTAssertEqual(store.status, .devicesAvailable)
        XCTAssertEqual(store.resolvedSDK?.rootPath, "/SDK")

        list.send(.success([]))
        await wait(for: "no devices") { store.status == .noDevices }
        XCTAssertEqual(store.devices, [])
        XCTAssertEqual(list.requests.count, 1)
    }

    func testShowsAFailureUntilTheNextList() async {
        let list = TestDeviceList([.phone()])
        let store = makeDeviceStore(deviceList: list)
        store.start()
        await waitForDeviceRefresh(in: store)

        list.send(.failure(.init(code: "ADB_FAILED", message: "adb exited with status 1.")))
        await wait(for: "the failure") { store.status == .adbFailure("adb exited with status 1.") }
        XCTAssertEqual(store.devices, [])

        list.send(.success([.phone()]))
        await wait(for: "the device") { store.status == .devicesAvailable }
    }

    func testAsksAgainWhenTheDeviceListStops() async {
        let list = TestDeviceList([.phone()])
        let store = makeDeviceStore(deviceList: list, retryDelay: .milliseconds(10))
        store.start()
        await waitForDeviceRefresh(in: store)

        list.end()
        await wait(for: "another request") { list.requests.count == 2 }
        list.send(.success([.phone(name: "Pixel 10")]))
        await wait(for: "the new list") { store.devices.map(\.displayName) == ["Pixel 10"] }
    }

    func testFollowsAnotherSDKOnceItIsTheOneToUse() async {
        let list = TestDeviceList([.phone()])
        let installed = SDKFolders(["/old"])
        let store = DeviceStore(
            sdkLocator: AndroidSDKLocator(
                environment: ["ANDROID_HOME": "/new", "ANDROID_SDK_ROOT": "/old"],
                homeDirectoryPath: "/Users/example",
                pathExists: { installed.contain($0) },
                isExecutable: { installed.contain($0.replacingOccurrences(of: "/platform-tools/adb", with: "")) }
            ),
            processRunner: ScriptedDeviceStoreProcessRunner(results: []),
            deviceList: list,
            mediaClipboard: TestMediaClipboard(),
            mediaNotifier: TestMediaNotifier()
        )
        store.followDevicesOfCurrentSDK()
        await waitForDeviceRefresh(in: store)
        store.followDevicesOfCurrentSDK()
        XCTAssertEqual(list.requests.map(\.rootPath), ["/old"])

        installed.set(["/old", "/new"])
        store.followDevicesOfCurrentSDK()
        await wait(for: "the new SDK") { store.resolvedSDK?.rootPath == "/new" }
        XCTAssertEqual(list.requests.map(\.rootPath), ["/old", "/new"])
        await wait(for: "the end of the old list") { list.cancellations == 1 }

        installed.set([])
        store.followDevicesOfCurrentSDK()
        XCTAssertEqual(store.status, .sdkUnavailable(.sdkNotFound))
        XCTAssertEqual(store.devices, [])
        XCTAssertNil(store.resolvedSDK)
        await wait(for: "the end of the new list") { list.cancellations == 2 }
    }

    func testStoppingEndsTheDeviceList() async {
        let list = TestDeviceList([.phone()])
        let store = makeDeviceStore(deviceList: list)
        store.start()
        await waitForDeviceRefresh(in: store)

        store.stop()
        await wait(for: "the end of the list") { list.cancellations == 1 }

        store.start()
        await wait(for: "a new request") { list.requests.count == 2 }
    }

    func testAnUnchangedListDoesNotInvalidateDevicePresentation() async {
        let list = TestDeviceList([.phone()])
        let store = makeDeviceStore(deviceList: list)
        store.start()
        await waitForDeviceRefresh(in: store)

        let changeExpectation = expectation(description: "unchanged list")
        changeExpectation.isInverted = true
        withObservationTracking {
            _ = store.devices
            _ = store.status
        } onChange: {
            changeExpectation.fulfill()
        }

        list.send(.success([.phone()]))

        await fulfillment(of: [changeExpectation], timeout: 0.1)
    }

    func testLoadsDisplayDetailsForAUsableDevice() async throws {
        let runner = ScriptedDeviceStoreProcessRunner(results: [
            successfulResult(standardOutput: "16\n"),
            successfulResult(standardOutput: "36\n"),
            successfulResult(standardOutput: "Physical size: 1080x2400\n"),
            successfulResult(standardOutput: "Physical density: 420\n"),
            successfulResult(standardOutput: "en-AU\n"),
            successfulResult(),
        ])
        let store = makeDeviceStore(processRunner: runner)
        store.start()
        await waitForDeviceRefresh(in: store)
        let device = try XCTUnwrap(store.devices.first)

        store.loadDeviceDetails(for: device)
        await waitForDeviceDetails(in: store, for: device)

        XCTAssertEqual(
            store.deviceDetails(for: device),
            AndroidDeviceDetails(
                androidVersion: "16",
                apiLevel: "36",
                screen: AndroidDeviceScreen(
                    physicalPixelSize: try XCTUnwrap(AndroidDisplaySize(width: 1080, height: 2400)),
                    logicalDensityDPI: 420
                ),
                languageIdentifier: "en-AU"
            )
        )
        let invocations = await runner.invocations
        XCTAssertEqual(
            invocations,
            [
                ["-s", "serial", "shell", "getprop", "ro.build.version.release"],
                ["-s", "serial", "shell", "getprop", "ro.build.version.sdk"],
                ["-s", "serial", "shell", "wm", "size"],
                ["-s", "serial", "shell", "wm", "density"],
                ["-s", "serial", "shell", "getprop", "persist.sys.locale"],
                ["-s", "serial", "shell", "dumpsys", "display"],
            ]
        )
    }

    func testRunsForegroundAppActionAndReportsTheResolvedPackage() async throws {
        let runner = ScriptedDeviceStoreProcessRunner(results: [
            successfulResult(
                standardOutput: "mResumedActivity: ActivityRecord{123 u0 com.example.app/.MainActivity t42}\n"
            ),
            successfulResult(),
        ])
        let store = makeDeviceStore(processRunner: runner)
        store.start()
        await waitForDeviceRefresh(in: store)
        let device = try XCTUnwrap(store.devices.first)

        store.performAppAction(.forceStop, for: device)
        await waitForAppActionFeedback(in: store)

        XCTAssertEqual(
            store.appActionFeedback,
            .success(
                AndroidAppActionOutcome(
                    action: .forceStop,
                    application: AndroidForegroundApplication(packageID: "com.example.app")
                )
            )
        )
        let invocations = await runner.invocations
        XCTAssertEqual(
            invocations,
            [
                ["-s", "serial", "shell", "dumpsys", "activity", "activities"],
                ["-s", "serial", "shell", "am", "force-stop", "com.example.app"],
            ]
        )
    }

    func testRequestsUninstallConfirmationForTheResolvedForegroundApp() async throws {
        let runner = ScriptedDeviceStoreProcessRunner(results: [
            successfulResult(
                standardOutput: "topResumedActivity=ActivityRecord{123 u0 com.example.app/.MainActivity t42}\n"
            ),
        ])
        let store = makeDeviceStore(processRunner: runner)
        store.start()
        await waitForDeviceRefresh(in: store)
        let device = try XCTUnwrap(store.devices.first)

        store.requestUninstallForegroundApp(for: device)
        await waitForUninstallRequest(in: store)

        XCTAssertEqual(
            store.foregroundAppUninstallRequest,
            ForegroundAppUninstallRequest(
                device: device,
                application: AndroidForegroundApplication(packageID: "com.example.app")
            )
        )
    }

    func testLaunchesDeepLinkOnTheSelectedDevice() async throws {
        let runner = ScriptedDeviceStoreProcessRunner(results: [
            successfulResult(standardOutput: "Status: ok\nComplete\n"),
        ])
        let store = makeDeviceStore(processRunner: runner)
        store.start()
        await waitForDeviceRefresh(in: store)
        let device = try XCTUnwrap(store.devices.first)
        let deepLink = try XCTUnwrap(
            AndroidDeepLink(uri: "https://techmeme.com", targetPackageID: "com.android.chrome")
        )

        store.launchDeepLink(deepLink, on: device)
        await waitForDeepLinkLaunchFeedback(in: store)

        XCTAssertEqual(
            store.deepLinkLaunchFeedback,
            .success(
                AndroidDeepLinkLaunchOutcome(deepLink: deepLink, deviceSerial: "serial"),
                deviceName: "Pixel 9"
            )
        )
        let invocations = await runner.invocations
        XCTAssertEqual(
            invocations,
            [
                [
                    "-s", "serial",
                    "shell", "am", "start", "-W",
                    "-a", "android.intent.action.VIEW",
                    "-d", "https://techmeme.com",
                    "-p", "com.android.chrome",
                ],
            ]
        )
    }

    func testUpdatesTheSelectedDeviceSystemSetting() async throws {
        let runner = ScriptedDeviceStoreProcessRunner(results: [
            successfulResult(),
            successfulResult(standardOutput: "Result: Parcel(NULL)"),
        ])
        let store = makeDeviceStore(processRunner: runner)
        store.start()
        await waitForDeviceRefresh(in: store)
        let device = try XCTUnwrap(store.devices.first)

        store.performDeviceSetting(.showGPURenderingBars, for: device)
        await waitForDeviceSettingFeedback(in: store)

        XCTAssertEqual(
            store.deviceSettingFeedback,
            .success(
                AndroidDeviceSettingOutcome(action: .showGPURenderingBars, deviceSerial: "serial"),
                deviceName: "Pixel 9"
            )
        )
        let invocations = await runner.invocations
        XCTAssertEqual(
            invocations,
            [
                [
                    "-s", "serial",
                    "shell", "setprop", "debug.hwui.profile", "visual_bars",
                ],
                ["-s", "serial", "shell", "service", "call", "activity", "1599295570"],
            ]
        )
    }

    func testCopiesCompletedRecordingWhenAutomaticMediaCopyIsEnabled() async throws {
        let suiteName = "DeviceStoreTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let mediaDirectory = FileManager.default.temporaryDirectory
            .appendingPathComponent("ADBuddyDeviceStoreTests-\(UUID().uuidString)", isDirectory: true)
        defer {
            try? FileManager.default.removeItem(at: mediaDirectory)
        }
        let preferences = AppPreferences(
            userDefaults: userDefaults,
            captureSettings: SettingsFile(),
            defaultScreenshotDirectory: mediaDirectory
        )
        let mediaClipboard = RecordingMediaClipboard()
        let store = DeviceStore(
            preferences: preferences,
            sdkLocator: sdkLocator,
            processRunner: ScriptedDeviceStoreProcessRunner(results: []),
            deviceList: TestDeviceList([.phone()]),
            mediaClipboard: mediaClipboard,
            mediaNotifier: TestMediaNotifier(),
            recorder: TestRecorder([TestRecorder.clips("a.mp4")])
        )
        store.start()
        await waitForDeviceRefresh(in: store)
        let device = try XCTUnwrap(store.devices.first)

        store.startScreenRecording(of: device, options: .default)
        await waitForScreenRecordingFeedback(in: store)

        XCTAssertEqual(mediaClipboard.recordingURLs.count, 1)
        XCTAssertEqual(mediaClipboard.recordingURLs.first?.pathExtension, "mp4")
        XCTAssertEqual(
            store.screenRecordingFeedback,
            .success(
                try XCTUnwrap(mediaClipboard.recordingURLs.first),
                warning: nil,
                copiedToClipboard: true
            )
        )
    }

    func testReportsMultipleClipsOnceAndCopiesAllPrimaryFiles() async throws {
        let suiteName = "DeviceStoreTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let mediaDirectory = FileManager.default.temporaryDirectory
            .appendingPathComponent("ADBuddyDeviceStoreTests-\(UUID().uuidString)", isDirectory: true)
        defer {
            try? FileManager.default.removeItem(at: mediaDirectory)
        }
        let preferences = AppPreferences(
            userDefaults: userDefaults,
            captureSettings: SettingsFile(),
            defaultScreenshotDirectory: mediaDirectory
        )
        let mediaClipboard = RecordingMediaClipboard()
        let notifier = RecordingSessionNotifier()
        let store = DeviceStore(
            preferences: preferences,
            sdkLocator: sdkLocator,
            processRunner: ScriptedDeviceStoreProcessRunner(results: []),
            deviceList: TestDeviceList([.phone()]),
            mediaClipboard: mediaClipboard,
            mediaNotifier: notifier,
            recorder: TestRecorder([TestRecorder.clips("a_01.mp4", "a_02.mp4", "a_03.mp4")])
        )
        store.start()
        await waitForDeviceRefresh(in: store)
        let device = try XCTUnwrap(store.devices.first)

        store.startScreenRecording(of: device, options: .default)
        await waitForScreenRecordingFeedback(in: store)

        XCTAssertEqual(mediaClipboard.recordingURLs.count, 3)
        XCTAssertEqual(mediaClipboard.recordingURLs.first?.pathExtension, "mp4")
        XCTAssertEqual(
            store.screenRecordingFeedback,
            .success(
                try XCTUnwrap(mediaClipboard.recordingURLs.first),
                warning: nil,
                copiedToClipboard: true,
                clipCount: 3
            )
        )
        await wait(for: "the notification") { await notifier.fileGroups.count > 0 }
        let groups = await notifier.fileGroups
        XCTAssertEqual(groups, [mediaClipboard.recordingURLs])
        XCTAssertNil(store.screenRecordingActivity)
    }

    private func makeRecordingStore(
        _ recorder: TestRecorder,
        notifier: any SavedMediaNotifying = TestMediaNotifier(),
        askAboutLease: @escaping (String, String) -> LeasedDeviceChoice = { _, _ in
            XCTFail("There is nothing to ask")
            return .cancel
        }
    ) async throws -> (DeviceStore, AndroidDevice) {
        let suiteName = "DeviceStoreTests.\(UUID().uuidString)"
        let userDefaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: suiteName) }
        let preferences = AppPreferences(
            userDefaults: userDefaults,
            captureSettings: SettingsFile(),
            defaultScreenshotDirectory: URL(fileURLWithPath: "/shots", isDirectory: true)
        )
        preferences.screenRecordingAddsFrame = true
        preferences.screenshotOverlaysDeviceDetails = true
        let store = DeviceStore(
            preferences: preferences,
            sdkLocator: sdkLocator,
            processRunner: ScriptedDeviceStoreProcessRunner(results: []),
            deviceList: TestDeviceList([.phone()]),
            mediaClipboard: TestMediaClipboard(),
            mediaNotifier: notifier,
            recorder: recorder,
            askAboutLease: askAboutLease
        )
        store.start()
        await waitForDeviceRefresh(in: store)
        return (store, try XCTUnwrap(store.devices.first))
    }

    private let taps = ScreenRecordingOptions(bitRateMegabitsPerSecond: 12, resolution: .fiftyPercent, showsTaps: true)

    func testARecordingGoesFromPreparingToSaved() async throws {
        let recorder = TestRecorder([TestRecorder.clips("a.mp4", warning: "It ended early.")])
        recorder.endsByItself = false
        recorder.finishes = false
        let notifier = RecordingSessionNotifier()
        let (store, device) = try await makeRecordingStore(recorder, notifier: notifier)

        store.startScreenRecording(of: device, options: taps)
        XCTAssertTrue(store.isPreparingScreenRecording(for: device))
        XCTAssertFalse(store.canStartScreenRecording(for: device))
        await wait(for: "the recording") { store.hasActiveScreenRecording }
        XCTAssertEqual(store.activeScreenRecordingDevice, device)
        let request = try XCTUnwrap(recorder.requests.first)
        XCTAssertEqual(request.serial, device.serial)
        XCTAssertEqual(request.folder.path, "/shots")
        XCTAssertEqual(request.options, taps)
        XCTAssertEqual(request.framing, .init(addsFrame: true, overlaysDeviceDetails: true))
        XCTAssertEqual(request.access, .control)

        store.stopScreenRecording(for: device)
        store.stopScreenRecording(for: device)
        XCTAssertTrue(store.isStoppingScreenRecording(for: device))
        await wait(for: "the request to stop") { recorder.stopped == 1 }
        XCTAssertNil(store.screenRecordingFeedback)
        recorder.finishes = true
        await waitForScreenRecordingFeedback(in: store)
        XCTAssertEqual(store.screenRecordingFeedback, .success(
            URL(fileURLWithPath: "/shots/a.mp4"), warning: "It ended early.", copiedToClipboard: true
        ))
        await wait(for: "the notification") { await notifier.bodies == ["It ended early."] }
        XCTAssertNil(store.screenRecordingActivity)
        XCTAssertTrue(store.canStartScreenRecording(for: device))
    }

    /// At the time limit there is nothing left to stop, but frames can take a minute.
    func testARecordingThatEndsByItselfIsNoLongerShownAsRecording() async throws {
        let recorder = TestRecorder([TestRecorder.clips("a.mp4")])
        recorder.finishes = false
        let (store, device) = try await makeRecordingStore(recorder)
        store.startScreenRecording(of: device, options: .default)
        await wait(for: "the frames") { store.isStoppingScreenRecording(for: device) }
        XCTAssertFalse(store.hasActiveScreenRecording)
        recorder.finishes = true
        await waitForScreenRecordingFeedback(in: store)
    }

    func testAFailedRecordingSaysWhyAndAllowsAnother() async throws {
        let recorder = TestRecorder([.failure(.init(code: "RECORDING_FAILED", message: "No picture.")), TestRecorder.clips("a.mp4")])
        let notifier = RecordingSessionNotifier()
        let (store, device) = try await makeRecordingStore(recorder, notifier: notifier)
        store.startScreenRecording(of: device, options: .default)
        await waitForScreenRecordingFeedback(in: store)
        XCTAssertEqual(store.screenRecordingFeedback, .failure("No picture."))
        await wait(for: "the notification") { await notifier.bodies == ["No picture."] }
        store.startScreenRecording(of: device, options: .default)
        await wait(for: "the second recording") { store.screenRecordingFeedback?.isSuccess == true }
    }

    func testShowsTapsOnSomebodyElsesDeviceOnlyAsChosen() async throws {
        let refusal = ScreenRecordingResult.failure(.init(code: "LEASE_HELD", message: "It is leased for tests."))
        for (choice, expected) in [
            (LeasedDeviceChoice.viewOnly, [DeviceAccess.control, .viewOnly]),
            (.continueAnyway, [.control, .controlDespiteLease]),
            (.cancel, [.control]),
        ] {
            let recorder = TestRecorder([refusal, TestRecorder.clips("a.mp4")])
            var questions: [String] = []
            let (store, device) = try await makeRecordingStore(recorder) { name, reason in
                questions.append("\(name): \(reason)")
                return choice
            }
            store.startScreenRecording(of: device, options: taps)
            await wait(for: "the end") { !questions.isEmpty && store.screenRecordingActivity == nil }
            XCTAssertEqual(questions, ["Pixel 9: It is leased for tests."])
            XCTAssertEqual(recorder.requests.map(\.access), expected)
            XCTAssertEqual(store.screenRecordingFeedback?.isSuccess, choice == .cancel ? nil : true)
        }
        // The answer to a second refusal is not another question.
        let recorder = TestRecorder([refusal, refusal])
        var questions = 0
        let (store, device) = try await makeRecordingStore(recorder) { _, _ in
            questions += 1
            return .continueAnyway
        }
        store.startScreenRecording(of: device, options: taps)
        await waitForScreenRecordingFeedback(in: store)
        XCTAssertEqual(store.screenRecordingFeedback, .failure("It is leased for tests."))
        XCTAssertEqual(questions, 1)
    }

    func testQuittingWaitsForTheClipsButNotForTheFrames() async throws {
        let recorder = TestRecorder([TestRecorder.clips("a.mp4", warning: "Taps are still shown.")])
        recorder.endsByItself = false
        recorder.saves = false
        recorder.finishes = false
        let (store, device) = try await makeRecordingStore(recorder)
        let nothing = await store.stopScreenRecordingToQuit()
        XCTAssertNil(nothing)
        store.startScreenRecording(of: device, options: .default)
        await wait(for: "the recording") { store.hasActiveScreenRecording }

        var hasQuit = false
        let quitting = Task {
            let problem = await store.stopScreenRecordingToQuit()
            hasQuit = true
            return problem
        }
        await wait(for: "the request to stop") { recorder.stopped == 1 }
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(hasQuit)
        recorder.saves = true
        // The frames are not done, so nothing else has said it.
        let problem = await quitting.value
        XCTAssertEqual(problem, "Taps are still shown.")
        XCTAssertNil(store.screenRecordingFeedback)
        recorder.finishes = true
        await waitForScreenRecordingFeedback(in: store)
    }

    func testQuittingWhileNothingIsRecordedYetSaysWhyAtOnce() async throws {
        let recorder = TestRecorder([.failure(.init(code: "RECORDING_FAILED", message: "Taps are still shown."))])
        let (store, device) = try await makeRecordingStore(recorder)
        store.startScreenRecording(of: device, options: .default)
        let start = ContinuousClock.now
        let problem = await store.stopScreenRecordingToQuit()
        XCTAssertEqual(problem, "Taps are still shown.")
        XCTAssertLessThan(ContinuousClock.now - start, .seconds(5))
    }

    func testQuittingWhilePreparingSaysThatThereIsNoRecording() async throws {
        let recorder = TestRecorder([.failure(.init(code: "CANCELED", message: "Canceled.\n\nTaps are still shown."))])
        let (store, device) = try await makeRecordingStore(recorder)
        store.startScreenRecording(of: device, options: .default)
        let problem = await store.stopScreenRecordingToQuit()
        XCTAssertEqual(problem, "It was stopped before anything was recorded.\n\nTaps are still shown.")
    }

    func testQuittingGivesUpOnClipsThatNeverCome() async throws {
        let recorder = TestRecorder([TestRecorder.clips("a.mp4")])
        recorder.saves = false
        let (store, device) = try await makeRecordingStore(recorder)
        store.startScreenRecording(of: device, options: .default)
        await wait(for: "the recording") { store.hasActiveScreenRecording }
        let problem = await store.stopScreenRecordingToQuit(atMost: .milliseconds(20))
        XCTAssertTrue(try XCTUnwrap(problem).contains("may be missing"))
        recorder.saves = true
        await waitForScreenRecordingFeedback(in: store)
    }

    func testTakesAScreenshotAsThePreferencesSay() async throws {
        let suiteName = "DeviceStoreTests.\(UUID().uuidString)"
        let userDefaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }
        let folder = URL(fileURLWithPath: "/shots", isDirectory: true)
        let preferences = AppPreferences(userDefaults: userDefaults, captureSettings: SettingsFile(), defaultScreenshotDirectory: folder)
        preferences.automaticallyCopyMedia = true
        preferences.screenshotAddsFrame = true
        preferences.screenshotAlsoSavesOriginal = true
        preferences.screenshotOverlaysDeviceDetails = true
        preferences.screenshotAlsoSavesFiftyPercentCopy = true
        let output = ScreenshotCaptureOutput(
            primaryFileURL: folder.appendingPathComponent("a_framed.png"),
            originalFileURL: folder.appendingPathComponent("a.png"),
            fiftyPercentFileURL: folder.appendingPathComponent("a_framed_50.png")
        )
        let screenshots = TestScreenshots([
            .success(output), .failure(.init(code: "DEVICE_NOT_READY", message: "It is gone.")),
        ])
        let clipboard = RecordingMediaClipboard()
        let notifier = RecordingSessionNotifier()
        let store = DeviceStore(
            preferences: preferences,
            sdkLocator: sdkLocator,
            processRunner: ScriptedDeviceStoreProcessRunner(results: []),
            deviceList: TestDeviceList([.phone()]),
            screenshots: screenshots,
            mediaClipboard: clipboard,
            mediaNotifier: notifier
        )
        store.start()
        await waitForDeviceRefresh(in: store)
        let device = try XCTUnwrap(store.devices.first)

        store.takeScreenshot(of: device)
        // The button can be pressed again before the first one is done.
        store.takeScreenshot(of: device)
        await wait(for: "the screenshot") { store.screenshotFeedback != nil }

        XCTAssertEqual(store.screenshotFeedback, .success(output, copiedToClipboard: true))
        XCTAssertEqual(clipboard.screenshotURLs, [output.primaryFileURL])
        await wait(for: "the notification") { await notifier.fileGroups == [[output.primaryFileURL]] }
        let expected = TestScreenshots.Request(
            serial: device.serial,
            sdkPath: "/SDK",
            folder: preferences.screenshotDirectory,
            framing: .init(addsFrame: true, alsoSavesOriginal: true, overlaysDeviceDetails: true),
            output: .init(alsoSavesFiftyPercentCopy: true)
        )
        let requests = await screenshots.requests
        XCTAssertEqual(requests, [expected])

        store.takeScreenshot(of: device)
        await wait(for: "the failure") { store.screenshotFeedback == .failure("It is gone.") }
        XCTAssertEqual(clipboard.screenshotURLs.count, 1)
    }

    func testRevealsSavedScreenshotsAndRecordingsWhenEnabled() async throws {
        let suiteName = "DeviceStoreTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let mediaDirectory = FileManager.default.temporaryDirectory
            .appendingPathComponent("ADBuddyDeviceStoreTests-\(UUID().uuidString)", isDirectory: true)
        defer {
            try? FileManager.default.removeItem(at: mediaDirectory)
        }
        let preferences = AppPreferences(
            userDefaults: userDefaults,
            captureSettings: SettingsFile(),
            defaultScreenshotDirectory: mediaDirectory
        )
        preferences.revealMediaInFinder = true
        let screenshotRevealed = expectation(description: "Screenshot revealed in Finder")
        let recordingRevealed = expectation(description: "Recording revealed in Finder")
        let finderRevealer = RecordingMediaFinderRevealer { fileURL in
            switch fileURL.pathExtension {
            case "png": screenshotRevealed.fulfill()
            case "mp4": recordingRevealed.fulfill()
            default: XCTFail("Unexpected revealed media: \(fileURL)")
            }
        }
        let store = DeviceStore(
            preferences: preferences,
            sdkLocator: sdkLocator,
            processRunner: ScriptedDeviceStoreProcessRunner(results: []),
            deviceList: TestDeviceList([.phone()]),
            screenshots: TestScreenshots([
                .success(.init(primaryFileURL: mediaDirectory.appendingPathComponent("a.png"), originalFileURL: nil)),
            ]),
            mediaClipboard: TestMediaClipboard(),
            mediaFinderRevealer: finderRevealer,
            mediaNotifier: TestMediaNotifier(),
            recorder: TestRecorder([TestRecorder.clips("a.mp4")])
        )
        store.start()
        await waitForDeviceRefresh(in: store)
        let device = try XCTUnwrap(store.devices.first)

        store.takeScreenshot(of: device)
        await fulfillment(of: [screenshotRevealed], timeout: 5)

        store.startScreenRecording(of: device, options: .default)
        await fulfillment(of: [recordingRevealed], timeout: 5)

        XCTAssertEqual(finderRevealer.mediaURLs.map(\.pathExtension), ["png", "mp4"])
    }

    private func makeDeviceStore(
        processRunner: any ProcessRunning = ScriptedDeviceStoreProcessRunner(results: []),
        deviceList: TestDeviceList = TestDeviceList([.phone()]),
        retryDelay: Duration = .seconds(5)
    ) -> DeviceStore {
        DeviceStore(
            sdkLocator: sdkLocator,
            processRunner: processRunner,
            deviceList: deviceList,
            deviceListRetryDelay: retryDelay,
            mediaClipboard: TestMediaClipboard(),
            mediaNotifier: TestMediaNotifier()
        )
    }

    private var sdkLocator: AndroidSDKLocator {
        AndroidSDKLocator(
            environment: ["ANDROID_HOME": "/SDK"],
            homeDirectoryPath: "/Users/example",
            pathExists: { $0 == "/SDK" },
            isExecutable: { $0 == "/SDK/platform-tools/adb" }
        )
    }

    private func waitForDeviceRefresh(in store: DeviceStore) async {
        await wait(for: "the devices") { store.status != .loading }
    }

    private func waitForDeviceDetails(in store: DeviceStore, for device: AndroidDevice) async {
        await wait(for: "Android device details") { store.deviceDetails(for: device) != nil }
    }

    private func waitForAppActionFeedback(in store: DeviceStore) async {
        await wait(for: "foreground app action feedback") { store.appActionFeedback != nil }
    }

    private func waitForUninstallRequest(in store: DeviceStore) async {
        await wait(for: "foreground app uninstall request") { store.foregroundAppUninstallRequest != nil }
    }

    private func waitForDeepLinkLaunchFeedback(in store: DeviceStore) async {
        await wait(for: "deep link launch feedback") { store.deepLinkLaunchFeedback != nil }
    }

    private func waitForDeviceSettingFeedback(in store: DeviceStore) async {
        await wait(for: "device setting feedback") { store.deviceSettingFeedback != nil }
    }

    private func waitForScreenRecordingFeedback(in store: DeviceStore) async {
        await wait(for: "screen recording feedback") { store.screenRecordingFeedback != nil }
    }

    /// Waits by the clock: how many turns other work takes differs from run to run.
    private func wait(for what: String, until isDone: () async -> Bool) async {
        let clock = ContinuousClock()
        let deadline = clock.now.advanced(by: .seconds(5))
        while clock.now < deadline {
            if await isDone() {
                return
            }
            try? await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("Timed out waiting for \(what).")
    }

    private func successfulResult(standardOutput: String = "") -> ProcessResult {
        ProcessResult(
            standardOutput: Data(standardOutput.utf8),
            standardError: Data(),
            exitStatus: 0,
            durationMilliseconds: 1,
            failureDescription: nil,
            wasCancelled: false
        )
    }
}

private final class SDKFolders: @unchecked Sendable {
    private let lock = NSLock()
    private var paths: Set<String>

    init(_ paths: Set<String>) { self.paths = paths }
    func set(_ paths: Set<String>) { lock.withLock { self.paths = paths } }
    func contain(_ path: String) -> Bool { lock.withLock { paths.contains(path) } }
}

private actor ScriptedDeviceStoreProcessRunner: ProcessRunning {
    private var results: [ProcessResult]
    private var recordedInvocations: [[String]] = []

    init(results: [ProcessResult]) {
        self.results = results
    }

    var invocations: [[String]] {
        recordedInvocations
    }

    func run(executablePath: String, arguments: [String]) async -> ProcessResult {
        recordedInvocations.append(arguments)
        return results.removeFirst()
    }
}

@MainActor
private struct TestMediaClipboard: MediaClipboardCopying {
    func copyScreenshot(at fileURL: URL) -> MediaClipboardCopyResult {
        .copied
    }

    func copyRecordings(at fileURLs: [URL]) -> MediaClipboardCopyResult {
        .copied
    }
}

@MainActor
private final class RecordingMediaClipboard: MediaClipboardCopying {
    private(set) var recordingURLs: [URL] = []
    private(set) var screenshotURLs: [URL] = []

    func copyScreenshot(at fileURL: URL) -> MediaClipboardCopyResult {
        screenshotURLs.append(fileURL)
        return .copied
    }

    func copyRecordings(at fileURLs: [URL]) -> MediaClipboardCopyResult {
        recordingURLs.append(contentsOf: fileURLs)
        return .copied
    }
}

@MainActor
private final class RecordingMediaFinderRevealer: MediaFinderRevealing {
    private(set) var mediaURLs: [URL] = []
    private let onReveal: (URL) -> Void

    init(onReveal: @escaping (URL) -> Void) {
        self.onReveal = onReveal
    }

    func revealMedia(at fileURL: URL) {
        mediaURLs.append(fileURL)
        onReveal(fileURL)
    }
}

private struct TestMediaNotifier: SavedMediaNotifying {
    func notifyAboutSavedMedia(at fileURLs: [URL], kind: SavedMediaNotificationKind) async {}
    func notifyAboutFailedRecording(_ message: String) async {}
}

private actor RecordingSessionNotifier: SavedMediaNotifying {
    private(set) var fileGroups: [[URL]] = []
    private(set) var bodies: [String] = []
    func notifyAboutSavedMedia(at fileURLs: [URL], kind: SavedMediaNotificationKind) async {
        fileGroups.append(fileURLs)
        bodies.append(kind.body(for: fileURLs[0]))
    }

    func notifyAboutFailedRecording(_ message: String) async {
        bodies.append(message)
    }
}
