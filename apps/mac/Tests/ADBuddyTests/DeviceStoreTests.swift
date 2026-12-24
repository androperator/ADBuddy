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

    func testLoadsTheDetailsOfAUsableDevice() async throws {
        let details = AndroidDeviceDetails(androidVersion: "16", apiLevel: "36", languageIdentifier: "en-AU")
        let control = TestDeviceControl()
        let (store, device) = try await makeControlStore(control)

        store.loadDeviceDetails(for: device)
        await wait(for: "the request") { control.requests == ["details on serial"] }
        XCTAssertNil(store.deviceDetails(for: device))

        control.details = .success(details)
        await wait(for: "the details") {
            store.loadDeviceDetails(for: device)
            return store.deviceDetails(for: device) == details
        }
        let count = control.requests.count
        store.loadDeviceDetails(for: device)
        XCTAssertEqual(control.requests.count, count)
    }

    func testLoadsTheDetailsOfADeviceThatTookOverTheSerial() async throws {
        let control = TestDeviceControl()
        control.details = .success(.init(androidVersion: "16", apiLevel: "36"))
        control.isHeld = true
        let list = TestDeviceList([.emulator(avd: "One")])
        let (store, device) = try await makeControlStore(control, list: list)
        store.loadDeviceDetails(for: device)
        await wait(for: "the request") { control.requests.count == 1 }
        list.send(.success([.emulator(avd: "Two")]))
        await wait(for: "the other") { store.devices.first?.displayName == "Two" }
        control.isHeld = false
        await wait(for: "the details") { store.deviceDetails(for: store.devices[0]) != nil }
        XCTAssertEqual(control.requests.count, 2)
    }

    func testForgetsTheDetailsOfADeviceThatLeft() async throws {
        let control = TestDeviceControl()
        control.details = .success(.init(androidVersion: "16", apiLevel: "36"))
        control.isHeld = true
        let list = TestDeviceList([.phone()])
        let (store, device) = try await makeControlStore(control, list: list)

        store.loadDeviceDetails(for: device)
        await wait(for: "the request") { control.requests.count == 1 }
        list.send(.success([]))
        await wait(for: "no devices") { store.devices.isEmpty }
        control.isHeld = false
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertNil(store.deviceDetails(for: device))
    }

    func testRunsAnActionOnWhicheverAppIsInFront() async throws {
        let control = TestDeviceControl()
        let (store, device) = try await makeControlStore(control)

        store.performAppAction(.forceStop, for: device)
        XCTAssertTrue(store.isPerformingAppAction(for: device))
        store.performAppAction(.start, for: device)
        await waitForAppActionFeedback(in: store)

        XCTAssertEqual(store.appActionFeedback, .success(.forceStop, .init(packageID: "com.front")))
        XCTAssertEqual(store.appActionFeedback?.detail, "Killed com.front.")
        XCTAssertEqual(control.requests, ["foreground on serial", "forceStop com.front on serial"])
        XCTAssertFalse(store.isPerformingAppAction(for: device))
    }

    func testUninstallsOnlyTheAppThatWasConfirmed() async throws {
        let control = TestDeviceControl()
        control.foreground = .success(.init(packageID: "com.first"))
        let (store, device) = try await makeControlStore(control)

        store.requestUninstallForegroundApp(for: device)
        await waitForUninstallRequest(in: store)
        let request = try XCTUnwrap(store.foregroundAppUninstallRequest)
        XCTAssertEqual(control.requests, ["foreground on serial"])
        control.foreground = .success(.init(packageID: "com.other"))
        store.confirmForegroundAppUninstall(request)
        await waitForAppActionFeedback(in: store)

        XCTAssertNil(store.foregroundAppUninstallRequest)
        XCTAssertEqual(control.requests, ["foreground on serial", "uninstall com.first on serial"])
        XCTAssertEqual(store.appActionFeedback, .success(.uninstall, .init(packageID: "com.first")))
        // It was answered already.
        store.confirmForegroundAppUninstall(request)
        XCTAssertFalse(store.isPerformingAppAction(for: device))
    }

    /// The question can be open for long, and emulators use the same serials again.
    func testUninstallsNothingFromTheNextEmulatorWithTheSameSerial() async throws {
        let control = TestDeviceControl()
        let list = TestDeviceList([.emulator(avd: "One")])
        let (store, device) = try await makeControlStore(control, list: list)
        store.requestUninstallForegroundApp(for: device)
        await waitForUninstallRequest(in: store)
        let request = try XCTUnwrap(store.foregroundAppUninstallRequest)

        list.send(.success([.emulator(avd: "Two")]))
        store.confirmForegroundAppUninstall(request)
        await waitForAppActionFeedback(in: store)
        XCTAssertEqual(control.requests, ["foreground on emulator-5554"])
        XCTAssertEqual(store.appActionFeedback, .failure("One was disconnected or replaced. Try again."))
        XCTAssertFalse(store.isPerformingAppAction(for: device))
    }

    func testKnowsADeviceAgain() async {
        let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/adb", source: .standardLocation)
        let one = AndroidDevice.emulator(avd: "One")
        for (list, isThere) in [
            ([AndroidDevice.phone(), one], true),
            // Neither its state nor a name that comes late makes it another one.
            ([.emulator(avd: "One", state: .offline)], true), ([.emulator(avd: nil)], true),
            ([.emulator(avd: "Two")], false), ([.emulator(serial: "emulator-5556", avd: "One")], false), ([], false),
        ] {
            let problem = await TestDeviceList(list).problem(with: one, sdk: sdk)
            XCTAssertEqual(problem == nil, isThere, "\(list)")
        }
        let list = TestDeviceList()
        list.send(.failure(.init(message: "No adb.")))
        let problem = await list.problem(with: one, sdk: sdk)
        XCTAssertEqual(problem?.message, "No adb.")
    }

    func testNeverAsksToUninstallAnUnknownApp() async throws {
        let control = TestDeviceControl()
        control.foreground = .failure(.init(code: "NO_FOREGROUND_APP", message: "No app is in front."))
        let (store, device) = try await makeControlStore(control)
        store.requestUninstallForegroundApp(for: device)
        await waitForAppActionFeedback(in: store)
        XCTAssertNil(store.foregroundAppUninstallRequest)
        XCTAssertEqual(store.appActionFeedback, .failure("No app is in front."))
    }

    func testOpensALinkOnTheSelectedDevice() async throws {
        let control = TestDeviceControl()
        let (store, device) = try await makeControlStore(control)
        let link = try XCTUnwrap(AndroidDeepLink(uri: "https://example.com", targetPackageID: "com.android.chrome"))

        store.presentDeepLinkLauncher(preselecting: device)
        store.launchDeepLink(link, on: device)
        await waitForDeepLinkLaunchFeedback(in: store)

        XCTAssertEqual(store.deepLinkLaunchFeedback, .success(link, deviceName: "Pixel 9"))
        XCTAssertFalse(store.isPresentingDeepLinkLauncher)
        XCTAssertEqual(control.requests, ["open https://example.com com.android.chrome on serial"])
    }

    func testChangesASettingOfTheSelectedDevice() async throws {
        let control = TestDeviceControl()
        let (store, device) = try await makeControlStore(control)

        store.performDeviceSetting(.showGPURenderingBars, for: device)
        await waitForDeviceSettingFeedback(in: store)
        XCTAssertEqual(store.deviceSettingFeedback, .success(.showGPURenderingBars, deviceName: "Pixel 9"))
        XCTAssertEqual(control.requests, ["showGPURenderingBars on serial"])

        // Android's Settings are to be seen on the device.
        store.performDeviceSetting(.openSystemSettings, for: device)
        await wait(for: "Settings") { !store.isPerformingDeviceSetting(for: device) }
        XCTAssertNil(store.deviceSettingFeedback)

        control.failures = ["serial": .init(code: "DEVICE_SETTING_FAILED", message: "The device refused the change.")]
        store.performDeviceSetting(.toggleDarkTheme, for: device)
        await waitForDeviceSettingFeedback(in: store)
        XCTAssertEqual(store.deviceSettingFeedback, .failure("The device refused the change."))
    }

    func testChangesALeasedDeviceOnlyIfThePersonSaysSo() async throws {
        let link = try XCTUnwrap(AndroidDeepLink(uri: "app:x"))
        for continues in [true, false] {
            let control = TestDeviceControl()
            control.failures = ["serial": TestDeviceControl.leaseHeld]
            let answers = TestLeaseAnswers(["Pixel 9": continues])
            let (store, device) = try await makeControlStore(control, answers: answers)
            store.presentDeepLinkLauncher(preselecting: device)

            store.performAppAction(.clearData, for: device)
            await wait(for: "the action") { !store.isPerformingAppAction(for: device) }
            store.performDeviceSetting(.enableDarkTheme, for: device)
            await wait(for: "the setting") { !store.isPerformingDeviceSetting(for: device) }
            store.launchDeepLink(link, on: device)
            await wait(for: "the link") { !store.isLaunchingDeepLink }

            XCTAssertEqual(answers.questions, Array(repeating: "Pixel 9: It is leased.", count: 3))
            let asked = ["clearData com.front on serial", "enableDarkTheme on serial", "open app:x  on serial"]
            XCTAssertEqual(
                control.requests,
                ["foreground on serial"] + (continues ? asked.flatMap { [$0, "\($0) despite lease"] } : asked)
            )
            // Whoever canceled knows it.
            XCTAssertEqual(store.appActionFeedback?.isSuccess, continues ? true : nil)
            XCTAssertEqual(store.deviceSettingFeedback?.isSuccess, continues ? true : nil)
            XCTAssertEqual(store.deepLinkLaunchFeedback?.isSuccess, continues ? true : nil)
            XCTAssertEqual(store.isPresentingDeepLinkLauncher, !continues)
        }
    }

    /// Whoever leased the device goes on using it while the question is open.
    func testClearsTheAppThatWasInFrontBeforeTheQuestion() async throws {
        let control = TestDeviceControl()
        control.failures = ["serial": TestDeviceControl.leaseHeld]
        let answers = TestLeaseAnswers(["Pixel 9": true])
        answers.meanwhile = { control.foreground = .success(.init(packageID: "com.other")) }
        let (store, device) = try await makeControlStore(control, answers: answers)
        store.performAppAction(.clearData, for: device)
        await waitForAppActionFeedback(in: store)
        XCTAssertEqual(control.requests, [
            "foreground on serial", "clearData com.front on serial", "clearData com.front on serial despite lease",
        ])
    }

    func testAnAnswerIsOnlyForTheDeviceThatWasAskedAbout() async throws {
        let successor = AndroidDevice(
            serial: "serial", displayName: "Other", connectionState: .connected, kind: .emulator,
            model: nil, product: nil, deviceCodeName: nil, transportID: "2"
        )
        for others in [[], [successor], [.phone(serial: "other")]] {
            let control = TestDeviceControl()
            control.failures = ["serial": TestDeviceControl.leaseHeld]
            let answers = TestLeaseAnswers(["Pixel 9": true], devices: others)
            let (store, device) = try await makeControlStore(control, answers: answers)
            store.performAppAction(.clearData, for: device)
            await waitForAppActionFeedback(in: store)
            XCTAssertEqual(control.requests, ["foreground on serial", "clearData com.front on serial"])
            XCTAssertEqual(
                store.appActionFeedback, .failure("Pixel 9 was disconnected or replaced. Try again.")
            )
        }
    }

    private func makeControlStore(
        _ control: TestDeviceControl, list: TestDeviceList = TestDeviceList([.phone()]),
        answers: TestLeaseAnswers = TestLeaseAnswers([:])
    ) async throws -> (DeviceStore, AndroidDevice) {
        let store = DeviceStore(
            sdkLocator: sdkLocator, deviceList: list, mediaClipboard: TestMediaClipboard(),
            mediaNotifier: TestMediaNotifier(), control: control, leaseQuestion: answers.question
        )
        store.start()
        await waitForDeviceRefresh(in: store)
        return (store, try XCTUnwrap(store.devices.first))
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
        list: TestDeviceList = TestDeviceList([.phone()]),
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
            deviceList: list,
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

    func testRecordsNoOtherDeviceThanTheOneThatWasAskedAbout() async throws {
        let recorder = TestRecorder([.failure(.init(code: "LEASE_HELD", message: "It is leased for tests."))])
        let list = TestDeviceList([.phone()])
        let (store, device) = try await makeRecordingStore(recorder, list: list) { _, _ in
            list.send(.success([.phone(serial: "other")]))
            return .continueAnyway
        }
        store.startScreenRecording(of: device, options: taps)
        await waitForScreenRecordingFeedback(in: store)
        XCTAssertEqual(store.screenRecordingFeedback, .failure("Pixel 9 was disconnected or replaced. Try again."))
        XCTAssertEqual(recorder.requests.count, 1)
        XCTAssertNil(store.screenRecordingActivity)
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
        deviceList: TestDeviceList = TestDeviceList([.phone()]),
        retryDelay: Duration = .seconds(5)
    ) -> DeviceStore {
        DeviceStore(
            sdkLocator: sdkLocator,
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
}

private final class SDKFolders: @unchecked Sendable {
    private let lock = NSLock()
    private var paths: Set<String>

    init(_ paths: Set<String>) { self.paths = paths }
    func set(_ paths: Set<String>) { lock.withLock { self.paths = paths } }
    func contain(_ path: String) -> Bool { lock.withLock { paths.contains(path) } }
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
