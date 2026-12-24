import Foundation
import Observation

@MainActor
@Observable
final class DeviceStore {
    /// How often to look whether the Android SDK is still where it was. This starts no program.
    private static let sdkCheckInterval: Duration = .seconds(1)

    let mirrors = DeviceMirrorStore()

    func mirrorDevice(_ device: AndroidDevice) {
        mirrors.open(device: device, sdk: resolvedSDK)
    }

    private let preferences: AppPreferences
    private let sdkLocator: AndroidSDKLocator
    private let deviceList: any DeviceListing
    private let screenshots: any ScreenshotTaking
    private let deviceListRetryDelay: Duration
    private let recorder: any ScreenRecording
    private let askAboutLease: (String, String) -> LeasedDeviceChoice
    private let control: any DeviceControlling
    private let leaseQuestion: LeaseQuestion
    private let mediaClipboard: any MediaClipboardCopying
    private let mediaFinderRevealer: any MediaFinderRevealing
    private let mediaNotifier: any SavedMediaNotifying
    private var sdkCheckTask: Task<Void, Never>?
    @ObservationIgnored
    private var deviceUpdatesTask: Task<Void, Never>?
    @ObservationIgnored
    private var sdkResolution: AndroidSDKResolution?
    @ObservationIgnored
    var onDevicesChange: (([AndroidDevice], AndroidSDK?) -> Void)?
    private var capturingDeviceSerials = Set<String>()
    @ObservationIgnored
    private var screenRecordingTask: Task<Void, Never>?
    @ObservationIgnored
    private var recordingIsSaved = Milestone()
    /// Why the last recording failed, or what went wrong with it besides frames.
    private var recordingProblem: String?
    private var screenRecordingFeedbackTimer: Task<Void, Never>?
    private var appActionDeviceSerials = Set<String>()
    private var deepLinkLaunchDeviceSerials = Set<String>()
    private var deviceSettingDeviceSerials = Set<String>()
    private var loadingDeviceDetailSerials = Set<String>()

    private(set) var devices: [AndroidDevice] = []
    private(set) var deviceDetailsBySerial: [String: AndroidDeviceDetails] = [:]
    private(set) var status: DeviceDiscoveryStatus = .loading
    private(set) var resolvedSDK: AndroidSDK?
    private(set) var screenshotFeedback: ScreenshotFeedback?
    var screenRecordingOptionsDevice: AndroidDevice?
    private(set) var screenRecordingActivity: ScreenRecordingActivity?
    private(set) var screenRecordingFeedback: ScreenRecordingFeedback?
    private(set) var appActionFeedback: AppActionFeedback?
    private(set) var foregroundAppUninstallRequest: ForegroundAppUninstallRequest?
    var isPresentingDeepLinkLauncher = false
    private(set) var deepLinkLauncherPreferredDeviceSerial: String?
    private(set) var deepLinkLaunchFeedback: DeepLinkLaunchFeedback?
    private(set) var deviceSettingFeedback: DeviceSettingFeedback?

    init(
        preferences: AppPreferences = AppPreferences(),
        sdkLocator: AndroidSDKLocator = AndroidSDKLocator(),
        deviceList: any DeviceListing = CommandLineTool(),
        screenshots: any ScreenshotTaking = CommandLineTool(),
        deviceListRetryDelay: Duration = .seconds(5),
        mediaClipboard: any MediaClipboardCopying = MediaClipboardService(),
        mediaFinderRevealer: any MediaFinderRevealing = MediaFinderRevealService(),
        mediaNotifier: any SavedMediaNotifying = MediaNotificationService(),
        recorder: any ScreenRecording = CommandLineTool(),
        askAboutLease: @escaping (String, String) -> LeasedDeviceChoice = { deviceName, reason in
            LeasedDeviceChoice.ask(
                about: deviceName, reason: reason, viewOnly: "Record Without Taps",
                harm: "Showing taps changes a setting of the device, which could disturb that work."
            )
        },
        control: any DeviceControlling = CommandLineTool(),
        leaseQuestion: LeaseQuestion = LeaseQuestion(harm: "This could disturb that work.")
    ) {
        self.preferences = preferences
        self.sdkLocator = sdkLocator
        self.deviceList = deviceList
        self.screenshots = screenshots
        self.deviceListRetryDelay = deviceListRetryDelay
        self.mediaClipboard = mediaClipboard
        self.mediaFinderRevealer = mediaFinderRevealer
        self.mediaNotifier = mediaNotifier
        self.recorder = recorder
        self.askAboutLease = askAboutLease
        self.control = control
        self.leaseQuestion = leaseQuestion
    }

    func start() {
        guard sdkCheckTask == nil else {
            return
        }

        AppLogger.devices.info("Starting to follow connected devices")
        followDevicesOfCurrentSDK()

        sdkCheckTask = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: Self.sdkCheckInterval)
                guard let self, !Task.isCancelled else {
                    return
                }
                self.followDevicesOfCurrentSDK()
            }
        }
    }

    func stop() {
        sdkCheckTask?.cancel()
        sdkCheckTask = nil
        deviceUpdatesTask?.cancel()
        deviceUpdatesTask = nil
        sdkResolution = nil
    }

    /// Does nothing while the SDK stays the same.
    func followDevicesOfCurrentSDK() {
        let resolution = sdkLocator.resolve()
        guard resolution != sdkResolution else {
            return
        }

        sdkResolution = resolution
        deviceUpdatesTask?.cancel()
        deviceUpdatesTask = nil
        switch resolution {
        case .unavailable(let failure):
            applyDeviceState(sdk: nil, devices: [], status: .sdkUnavailable(failure))
        case .found(let sdk):
            deviceUpdatesTask = Task { [weak self, deviceList, deviceListRetryDelay] in
                while !Task.isCancelled {
                    for await update in deviceList.deviceUpdates(sdk: sdk) {
                        guard let self, !Task.isCancelled else {
                            return
                        }
                        self.apply(update, sdk: sdk)
                    }
                    try? await Task.sleep(for: deviceListRetryDelay)
                }
            }
        }
    }

    func isCapturingScreenshot(for device: AndroidDevice) -> Bool {
        capturingDeviceSerials.contains(device.serial)
    }

    func deviceDetails(for device: AndroidDevice) -> AndroidDeviceDetails? {
        deviceDetailsBySerial[device.serial]
    }

    func loadDeviceDetails(for device: AndroidDevice, refresh: Bool = false) {
        guard device.isUsable,
              let resolvedSDK,
              (refresh || deviceDetailsBySerial[device.serial] == nil),
              loadingDeviceDetailSerials.insert(device.serial).inserted else {
            return
        }

        Task { [weak self, control] in
            let result = await control.details(of: device.serial, sdk: resolvedSDK)
            guard let self, !Task.isCancelled else {
                return
            }

            self.loadingDeviceDetailSerials.remove(device.serial)
            guard let now = self.devices.first(where: { $0.serial == device.serial }) else {
                return
            }
            guard now.isSameConnection(as: device) else {
                self.loadDeviceDetails(for: now)
                return
            }
            switch result {
            case .success(let details):
                self.deviceDetailsBySerial[device.serial] = details
            case .failure(let error):
                AppLogger.devices.error("No device details: \(error.code ?? error.message, privacy: .public)")
            }
        }
    }

    func takeScreenshot(of device: AndroidDevice) {
        guard device.isUsable else {
            showScreenshotFeedback(.failure("\(device.displayName) is not available for screenshots."))
            return
        }

        guard let resolvedSDK else {
            showScreenshotFeedback(.failure("ADB is not currently available. Device discovery will retry automatically."))
            return
        }

        guard capturingDeviceSerials.insert(device.serial).inserted else {
            return
        }

        screenshotFeedback = nil
        AppLogger.screenshot.info("Starting screenshot capture")

        let screenshots = screenshots
        let destination = preferences.screenshotDirectory
        let framing = ScreenshotFramingOptions(
            addsFrame: preferences.screenshotAddsFrame,
            alsoSavesOriginal: preferences.screenshotAlsoSavesOriginal,
            overlaysDeviceDetails: preferences.screenshotOverlaysDeviceDetails
        )
        let output = ScreenshotOutputOptions(
            alsoSavesFiftyPercentCopy: preferences.screenshotAlsoSavesFiftyPercentCopy
        )

        Task { [weak self] in
            let result = await screenshots.screenshot(
                ofDevice: device.serial,
                sdk: resolvedSDK,
                in: destination,
                framing: framing,
                output: output
            )
            guard let self, !Task.isCancelled else {
                return
            }

            capturingDeviceSerials.remove(device.serial)

            switch result {
            case .success(let output):
                let copiedToClipboard = copyScreenshotToClipboardIfNeeded(at: output.primaryFileURL)
                revealMediaInFinderIfNeeded(at: output.savedFileURLs)
                AppLogger.screenshot.info("Screenshot capture succeeded")
                showScreenshotFeedback(.success(output, copiedToClipboard: copiedToClipboard))

                let mediaNotifier = mediaNotifier
                Task {
                    await mediaNotifier.notifyAboutSavedMedia(
                        at: [output.primaryFileURL],
                        kind: .screenshot(copiedToClipboard: copiedToClipboard)
                    )
                }
            case .failure(let error):
                // With a code, the message can hold private paths.
                AppLogger.screenshot.error("Screenshot capture failed: \(error.code ?? error.message, privacy: .public)")
                showScreenshotFeedback(.failure(error.message))
            }
        }
    }

    func clearScreenshotFeedback(ifMatching feedback: ScreenshotFeedback) {
        guard screenshotFeedback == feedback else {
            return
        }
        screenshotFeedback = nil
    }

    var screenRecordingOptions: ScreenRecordingOptions {
        preferences.screenRecordingOptions
    }

    func presentScreenRecordingOptions(for device: AndroidDevice) {
        guard device.isUsable else {
            showScreenRecordingFeedback(.failure("\(device.displayName) is not available for recording."))
            return
        }
        guard screenRecordingActivity == nil else {
            showScreenRecordingFeedback(.failure("Finish the current recording before starting another one."))
            return
        }

        AppLogger.recording.info("Screen recording options requested")
        screenRecordingOptionsDevice = device
    }

    func dismissScreenRecordingOptions() {
        screenRecordingOptionsDevice = nil
    }

    func startScreenRecording(of device: AndroidDevice, options: ScreenRecordingOptions) {
        screenRecordingOptionsDevice = nil

        guard device.isUsable else {
            showScreenRecordingFeedback(.failure("\(device.displayName) is not available for recording."))
            return
        }
        guard let resolvedSDK else {
            showScreenRecordingFeedback(.failure("ADB is not currently available. Device discovery will retry automatically."))
            return
        }
        guard screenRecordingActivity == nil else {
            showScreenRecordingFeedback(.failure("Finish the current recording before starting another one."))
            return
        }
        if let validationMessage = options.validationMessage {
            showScreenRecordingFeedback(.failure(validationMessage))
            return
        }

        preferences.screenRecordingOptions = options

        screenRecordingActivity = .preparing(device)
        screenRecordingFeedback = nil
        AppLogger.recording.info("Preparing screen recording")

        var request = ScreenRecordingRequest(
            serial: device.serial,
            sdk: resolvedSDK,
            folder: preferences.screenshotDirectory,
            options: options,
            framing: ScreenRecordingFramingOptions(
                addsFrame: preferences.screenRecordingAddsFrame,
                overlaysDeviceDetails: preferences.screenshotOverlaysDeviceDetails
            )
        )
        let isSaved = Milestone()
        recordingIsSaved = isSaved
        recordingProblem = nil
        screenRecordingTask = Task {
            defer { isSaved.giveUp() }
            var result = await record(request, of: device, isSaved: isSaved)
            if case .failure(let error) = result, error.isAboutLease, !Task.isCancelled {
                switch askAboutLease(device.displayName, error.message) {
                case .viewOnly:
                    request.access = .viewOnly
                case .continueAnyway:
                    request.access = .controlDespiteLease
                case .cancel:
                    screenRecordingActivity = nil
                    screenRecordingTask = nil
                    return
                }
                if let problem = await deviceList.problem(with: device, sdk: resolvedSDK) {
                    result = .failure(problem)
                } else if !Task.isCancelled {
                    result = await record(request, of: device, isSaved: isSaved)
                }
            }
            finishScreenRecording(with: result)
        }
    }

    private func record(
        _ request: ScreenRecordingRequest,
        of device: AndroidDevice,
        isSaved: Milestone
    ) async -> ScreenRecordingResult {
        await recorder.record(request) { [weak self] stage in
            switch stage {
            case .started:
                self?.screenRecordingActivity = .recording(device)
                AppLogger.recording.info("Screen recording started")
            case .saved(let warning):
                self?.recordingProblem = warning
                self?.screenRecordingActivity = .stopping(device)
                isSaved.reach()
            }
        }
    }

    /// Returns once every clip is safe. Frames are still drawn after the app has quit.
    ///
    /// The answer is what the user has to know, as nothing can tell them afterwards.
    func stopScreenRecordingToQuit(atMost limit: Duration = .seconds(20)) async -> String? {
        guard let screenRecordingTask else {
            return nil
        }
        screenRecordingTask.cancel()
        let isSaved = await recordingIsSaved.wait(atMost: limit)
        if !isSaved, recordingProblem == nil, self.screenRecordingTask != nil {
            return "It took too long to save, so part of it may be missing. "
                + "Look in \(preferences.screenshotDirectory.path)."
        }
        return recordingProblem
    }

    func canStartScreenRecording(for device: AndroidDevice) -> Bool {
        device.supportsSystemActions && screenRecordingActivity == nil
    }

    var hasActiveScreenRecording: Bool {
        if case .recording = screenRecordingActivity {
            return true
        }
        return false
    }

    var activeScreenRecordingDevice: AndroidDevice? {
        guard case .recording(let device) = screenRecordingActivity else {
            return nil
        }
        return device
    }

    func canStopScreenRecording(for device: AndroidDevice) -> Bool {
        guard case .recording(let current) = screenRecordingActivity else {
            return false
        }
        return current.serial == device.serial
    }

    func isPreparingScreenRecording(for device: AndroidDevice) -> Bool {
        guard case .preparing(let current) = screenRecordingActivity else {
            return false
        }
        return current.serial == device.serial
    }

    func isStoppingScreenRecording(for device: AndroidDevice) -> Bool {
        guard case .stopping(let current) = screenRecordingActivity else {
            return false
        }
        return current.serial == device.serial
    }

    func stopScreenRecording(for device: AndroidDevice) {
        guard canStopScreenRecording(for: device) else {
            return
        }

        screenRecordingActivity = .stopping(device)
        AppLogger.recording.info("Stopping screen recording")
        screenRecordingTask?.cancel()
    }

    func clearScreenRecordingFeedback(ifMatching feedback: ScreenRecordingFeedback) {
        guard screenRecordingFeedback == feedback else {
            return
        }
        screenRecordingFeedback = nil
    }

    func isPerformingAppAction(for device: AndroidDevice) -> Bool {
        appActionDeviceSerials.contains(device.serial)
    }

    func performAppAction(_ action: AndroidAppAction, for device: AndroidDevice) {
        withForegroundApp(of: device) { [self] app, sdk in await perform(action, on: app, device: device, sdk: sdk) }
    }

    /// Finds out once which app is meant. Another can come forward while the person is asked something.
    private func withForegroundApp(
        of device: AndroidDevice,
        _ use: @escaping @MainActor (AndroidForegroundApplication, AndroidSDK) async -> Void
    ) {
        guard let sdk = beginAppAction(for: device) else {
            return
        }
        Task {
            let result = await control.foregroundApp(on: device.serial, sdk: sdk)
            if case .success(let app) = result {
                await use(app, sdk)
            }
            appActionDeviceSerials.remove(device.serial)
            if case .failure(let error) = result {
                failAppAction(error)
            }
        }
    }

    private func perform(
        _ action: AndroidAppAction, on app: AndroidForegroundApplication, device: AndroidDevice, sdk: AndroidSDK
    ) async {
        let result = await leaseQuestion.asking(about: device, sdk: sdk) { [control] despiteLease in
            await control.perform(action, on: app, device: device.serial, sdk: sdk, despiteLease: despiteLease)
        }
        switch result {
        case .success(let app):
            AppLogger.appActions.info("Completed Android app action")
            showAppActionFeedback(.success(action, app))
        case .failure(let error):
            failAppAction(error)
        case nil:
            break
        }
    }

    func requestUninstallForegroundApp(for device: AndroidDevice) {
        withForegroundApp(of: device) { [self] app, _ in
            foregroundAppUninstallRequest = ForegroundAppUninstallRequest(device: device, application: app)
        }
    }

    func cancelForegroundAppUninstall() {
        foregroundAppUninstallRequest = nil
    }

    func confirmForegroundAppUninstall(_ request: ForegroundAppUninstallRequest) {
        guard foregroundAppUninstallRequest == request, !isPerformingAppAction(for: request.device) else {
            return
        }
        foregroundAppUninstallRequest = nil
        guard let sdk = beginAppAction(for: request.device) else {
            return
        }
        Task {
            if let problem = await deviceList.problem(with: request.device, sdk: sdk) {
                failAppAction(problem)
            } else {
                await perform(.uninstall, on: request.application, device: request.device, sdk: sdk)
            }
            appActionDeviceSerials.remove(request.device.serial)
        }
    }

    func clearAppActionFeedback(ifMatching feedback: AppActionFeedback) {
        guard appActionFeedback == feedback else {
            return
        }
        appActionFeedback = nil
    }

    func isPerformingDeviceSetting(for device: AndroidDevice) -> Bool {
        deviceSettingDeviceSerials.contains(device.serial)
    }

    func performDeviceSetting(_ action: AndroidDeviceSettingAction, for device: AndroidDevice) {
        guard device.isUsable else {
            showDeviceSettingFeedback(.failure("\(device.displayName) is not available for device settings."))
            return
        }
        guard let resolvedSDK else {
            showDeviceSettingFeedback(.failure("ADB is not currently available. Device discovery will retry automatically."))
            return
        }
        guard deviceSettingDeviceSerials.insert(device.serial).inserted else {
            return
        }

        deviceSettingFeedback = nil
        AppLogger.deviceSettings.info("Android device setting requested")

        Task {
            let result = await leaseQuestion.asking(about: device, sdk: resolvedSDK) { [control] despiteLease in
                await control.change(action, on: device.serial, sdk: resolvedSDK, despiteLease: despiteLease)
            }
            deviceSettingDeviceSerials.remove(device.serial)
            switch result {
            case .success:
                if action != .openSystemSettings {
                    showDeviceSettingFeedback(.success(action, deviceName: device.displayName))
                }
            case .failure(let error):
                AppLogger.deviceSettings.error("Android device setting failed: \(error.code ?? error.message, privacy: .public)")
                showDeviceSettingFeedback(.failure(error.message))
            case nil:
                break
            }
        }
    }

    func clearDeviceSettingFeedback(ifMatching feedback: DeviceSettingFeedback) {
        guard deviceSettingFeedback == feedback else {
            return
        }
        deviceSettingFeedback = nil
    }

    var isLaunchingDeepLink: Bool {
        !deepLinkLaunchDeviceSerials.isEmpty
    }

    func presentDeepLinkLauncher(preselecting device: AndroidDevice? = nil) {
        let usableDevices = devices.filter(\.supportsSystemActions)
        guard !usableDevices.isEmpty else {
            showDeepLinkLaunchFeedback(.failure("Connect a usable Android device before opening a link."))
            return
        }

        if let device, device.supportsSystemActions {
            deepLinkLauncherPreferredDeviceSerial = device.serial
        } else {
            deepLinkLauncherPreferredDeviceSerial = usableDevices.first?.serial
        }
        isPresentingDeepLinkLauncher = true
    }

    func dismissDeepLinkLauncher() {
        guard !isLaunchingDeepLink else {
            return
        }
        isPresentingDeepLinkLauncher = false
    }

    func launchDeepLink(_ deepLink: AndroidDeepLink, on device: AndroidDevice) {
        guard device.isUsable else {
            showDeepLinkLaunchFeedback(.failure("\(device.displayName) is not available for opening links."))
            return
        }
        guard let resolvedSDK else {
            showDeepLinkLaunchFeedback(.failure("ADB is not currently available. Device discovery will retry automatically."))
            return
        }
        guard deepLinkLaunchDeviceSerials.insert(device.serial).inserted else {
            return
        }

        deepLinkLaunchFeedback = nil
        AppLogger.deepLinks.info("Android deep link launch requested")

        Task {
            let result = await leaseQuestion.asking(about: device, sdk: resolvedSDK) { [control] despiteLease in
                await control.open(deepLink, on: device.serial, sdk: resolvedSDK, despiteLease: despiteLease)
            }
            deepLinkLaunchDeviceSerials.remove(device.serial)
            guard let result else {
                // The person may want another device, so the launcher stays.
                return
            }
            isPresentingDeepLinkLauncher = false
            switch result {
            case .success:
                AppLogger.deepLinks.info("Android deep link launched")
                showDeepLinkLaunchFeedback(.success(deepLink, deviceName: device.displayName))
            case .failure(let error):
                AppLogger.deepLinks.error("Android deep link launch failed: \(error.code ?? error.message, privacy: .public)")
                showDeepLinkLaunchFeedback(.failure(error.message))
            }
        }
    }

    func clearDeepLinkLaunchFeedback(ifMatching feedback: DeepLinkLaunchFeedback) {
        guard deepLinkLaunchFeedback == feedback else {
            return
        }
        deepLinkLaunchFeedback = nil
    }

    private func apply(_ update: DeviceListResult, sdk: AndroidSDK) {
        switch update {
        case .success(let devices):
            AppLogger.devices.debug("\(devices.count, privacy: .public) devices are connected")
            applyDeviceState(sdk: sdk, devices: devices, status: devices.isEmpty ? .noDevices : .devicesAvailable)
        case .failure(let error):
            AppLogger.devices.error("No device list: \(error.message, privacy: .public)")
            applyDeviceState(sdk: sdk, devices: [], status: .adbFailure(error.message))
        }
    }

    private func applyDeviceState(
        sdk: AndroidSDK?,
        devices: [AndroidDevice],
        status: DeviceDiscoveryStatus
    ) {
        let hasChanged = resolvedSDK != sdk || self.devices != devices
        if resolvedSDK != sdk {
            resolvedSDK = sdk
        }
        if self.devices != devices {
            self.devices = devices
        }
        let activeDeviceSerials = Set(devices.map(\.serial))
        let currentDetails = deviceDetailsBySerial.filter { activeDeviceSerials.contains($0.key) }
        if deviceDetailsBySerial != currentDetails {
            deviceDetailsBySerial = currentDetails
        }
        loadingDeviceDetailSerials.formIntersection(activeDeviceSerials)
        if self.status != status {
            self.status = status
        }
        if hasChanged {
            onDevicesChange?(devices, sdk)
        }
    }

    private func showScreenshotFeedback(_ feedback: ScreenshotFeedback) {
        screenshotFeedback = feedback
        let timeout: Duration = feedback.isSuccess ? .seconds(4) : .seconds(8)

        Task { [weak self, feedback] in
            try? await Task.sleep(for: timeout)
            self?.clearScreenshotFeedback(ifMatching: feedback)
        }
    }

    private func finishScreenRecording(with result: ScreenRecordingResult) {
        screenRecordingTask = nil
        screenRecordingActivity = nil

        switch result {
        case .success(let output):
            let copiedToClipboard = copyRecordingToClipboardIfNeeded(at: output.primaryFileURLs)
            revealMediaInFinderIfNeeded(at: output.savedFileURLs)
            AppLogger.recording.info("Screen recording saved")
            showScreenRecordingFeedback(
                .success(
                    output.clips[0].primaryFileURL,
                    warning: output.warning,
                    copiedToClipboard: copiedToClipboard,
                    clipCount: output.clips.count
                )
            )

            let mediaNotifier = mediaNotifier
            Task {
                await mediaNotifier.notifyAboutSavedMedia(
                    at: output.primaryFileURLs,
                    kind: .recording(
                        copiedToClipboard: copiedToClipboard,
                        clipCount: output.clips.count,
                        warning: output.warning
                    )
                )
            }
        case .failure(let error):
            // With a code, the message can hold private paths.
            AppLogger.recording.error("Screen recording failed: \(error.code ?? error.message, privacy: .public)")
            // The command only says that it was canceled, which the user knows.
            let message = error.code == "CANCELED"
                ? error.message.replacingOccurrences(of: "Canceled.", with: "It was stopped before anything was recorded.")
                : error.message
            recordingProblem = message
            showScreenRecordingFeedback(.failure(message))
            let mediaNotifier = mediaNotifier
            Task { await mediaNotifier.notifyAboutFailedRecording(message) }
        }
    }

    private func showScreenRecordingFeedback(_ feedback: ScreenRecordingFeedback) {
        screenRecordingFeedback = feedback
        let timeout: Duration = feedback.needsAttention ? .seconds(30) : .seconds(6)

        // An earlier one with the same words would take this one away too soon.
        screenRecordingFeedbackTimer?.cancel()
        screenRecordingFeedbackTimer = Task { [weak self, feedback] in
            guard (try? await Task.sleep(for: timeout)) != nil else { return }
            self?.clearScreenRecordingFeedback(ifMatching: feedback)
        }
    }

    private func beginAppAction(for device: AndroidDevice) -> AndroidSDK? {
        guard device.isUsable else {
            showAppActionFeedback(.failure("\(device.displayName) is not available for app actions."))
            return nil
        }
        guard let resolvedSDK else {
            showAppActionFeedback(.failure("ADB is not currently available. Device discovery will retry automatically."))
            return nil
        }
        guard appActionDeviceSerials.insert(device.serial).inserted else {
            return nil
        }

        appActionFeedback = nil
        AppLogger.appActions.info("Foreground Android app action requested")
        return resolvedSDK
    }

    private func failAppAction(_ error: CommandLineToolError) {
        AppLogger.appActions.error("Android app action failed: \(error.code ?? error.message, privacy: .public)")
        showAppActionFeedback(.failure(error.message))
    }

    private func showAppActionFeedback(_ feedback: AppActionFeedback) {
        appActionFeedback = feedback
        let timeout: Duration = feedback.isSuccess ? .seconds(4) : .seconds(8)

        Task { [weak self, feedback] in
            try? await Task.sleep(for: timeout)
            self?.clearAppActionFeedback(ifMatching: feedback)
        }
    }

    private func showDeepLinkLaunchFeedback(_ feedback: DeepLinkLaunchFeedback) {
        deepLinkLaunchFeedback = feedback
        let timeout: Duration = feedback.isSuccess ? .seconds(4) : .seconds(8)

        Task { [weak self, feedback] in
            try? await Task.sleep(for: timeout)
            self?.clearDeepLinkLaunchFeedback(ifMatching: feedback)
        }
    }

    private func showDeviceSettingFeedback(_ feedback: DeviceSettingFeedback) {
        deviceSettingFeedback = feedback
        let timeout: Duration = feedback.isSuccess ? .seconds(4) : .seconds(8)

        Task { [weak self, feedback] in
            try? await Task.sleep(for: timeout)
            self?.clearDeviceSettingFeedback(ifMatching: feedback)
        }
    }

    private func copyScreenshotToClipboardIfNeeded(at fileURL: URL) -> Bool {
        guard preferences.automaticallyCopyMedia else {
            return false
        }

        switch mediaClipboard.copyScreenshot(at: fileURL) {
        case .copied:
            AppLogger.screenshot.info("Copied screenshot to clipboard")
            return true
        case .failed(let message):
            AppLogger.screenshot.error("Could not copy screenshot to clipboard: \(message, privacy: .public)")
            return false
        }
    }

    private func copyRecordingToClipboardIfNeeded(at fileURLs: [URL]) -> Bool {
        guard preferences.automaticallyCopyMedia else {
            return false
        }

        switch mediaClipboard.copyRecordings(at: fileURLs) {
        case .copied:
            AppLogger.recording.info("Copied recording to clipboard")
            return true
        case .failed(let message):
            AppLogger.recording.error("Could not copy recording to clipboard: \(message, privacy: .public)")
            return false
        }
    }

    private func revealMediaInFinderIfNeeded(at fileURLs: [URL]) {
        guard preferences.revealMediaInFinder else {
            return
        }
        for fileURL in fileURLs {
            mediaFinderRevealer.revealMedia(at: fileURL)
        }
        AppLogger.devices.info("Revealed saved media in Finder")
    }
}
