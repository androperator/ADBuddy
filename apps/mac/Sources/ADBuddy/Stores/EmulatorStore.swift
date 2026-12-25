import ADBuddyCore
import Foundation
import Observation

enum EmulatorDiscoveryStatus: Equatable {
    case loading
    case ready
    case unavailable(AndroidEmulatorFailure)
}

enum EmulatorFeedback: Equatable {
    case startRequested(AndroidVirtualDevice, AndroidEmulatorStartMode)
    case stopRequested(AndroidVirtualDevice)
    case windowActivationFailed(AndroidVirtualDevice)
    case failure(AndroidEmulatorFailure)

    var isSuccess: Bool {
        switch self {
        case .startRequested, .stopRequested:
            return true
        case .windowActivationFailed, .failure:
            return false
        }
    }

    var title: String {
        switch self {
        case .startRequested:
            "Starting Android Emulator"
        case .stopRequested:
            "Stopping Android Emulator"
        case .windowActivationFailed:
            "Could Not Reveal Host Window"
        case .failure(let failure):
            failure.title
        }
    }

    var detail: String {
        switch self {
        case .startRequested(let virtualDevice, let mode):
            "\(mode.displayName) requested for \(virtualDevice.name)."
        case .stopRequested(let virtualDevice):
            "Stop requested for \(virtualDevice.name)."
        case .windowActivationFailed(let virtualDevice):
            "No host macOS window is available for \(virtualDevice.name)."
        case .failure(let failure):
            failure.detail
        }
    }
}

enum AndroidEmulatorFailure: Error, Equatable {
    case sdkUnavailable(AndroidSDKFailure)
    case listFailed(String)
    /// It ended while it was starting.
    case launchFailed(String)
    /// It is as it was before.
    case blocked(String)

    var title: String {
        switch self {
        case .sdkUnavailable(let failure):
            failure.title
        case .listFailed:
            "Could Not List Android Emulators"
        case .launchFailed:
            "Could Not Open Android Emulator"
        case .blocked:
            "Emulator Is Not Available"
        }
    }

    var detail: String {
        switch self {
        case .sdkUnavailable(let failure):
            failure.detail
        case .listFailed(let message), .launchFailed(let message), .blocked(let message):
            message
        }
    }
}

@MainActor
@Observable
final class EmulatorStore {
    private let sdkLocator: AndroidSDKLocator
    private let processRunner: any ProcessRunning
    private let emulators: any EmulatorControlling
    private let appearanceSDK: (AndroidSDK) -> AndroidSDK?
    var clearLeaseConfirmationVirtualDevice: AndroidVirtualDevice?
    private var pollingTask: Task<Void, Never>?
    private var diskUsageTask: Task<Void, Never>?
    private var lastDiskUsageRefresh: Date?
    private var measuredDiskUsageNames: Set<String> = []
    private var isLoadingVirtualDevices = false
    private var connectedEmulatorDevices: [AndroidDevice] = []
    private var resolvedSDK: AndroidSDK?
    private var runningStatusRefreshID = UUID()
    private var emulatorWindowPresentations: [String: EmulatorWindowPresentation] = [:]

    private(set) var virtualDevices: [AndroidVirtualDevice] = []
    private(set) var status: EmulatorDiscoveryStatus = .loading
    private(set) var feedback: EmulatorFeedback?
    var deleteConfirmationVirtualDevice: AndroidVirtualDevice?
    var deletionError: String?
    private(set) var deletingNames: Set<String> = []
    private var discoveryRevision = UUID()
    /// The start that decides about an emulator's status. Stopping it ends that.
    private var launchAttempts: [String: UUID] = [:]
    var wipeDataConfirmationVirtualDevice: AndroidVirtualDevice?

    init(
        sdkLocator: AndroidSDKLocator = AndroidSDKLocator(),
        processRunner: any ProcessRunning = ProcessRunner(),
        emulators: any EmulatorControlling = CommandLineTool(),
        appearanceSDK: @escaping (AndroidSDK) -> AndroidSDK? = { sdk in
            guard let appearance = try? EmulatorAppearanceSDK(stock: sdk), appearance.isEnabled else { return nil }
            return appearance.sdk
        }
    ) {
        self.sdkLocator = sdkLocator
        self.processRunner = processRunner
        self.emulators = emulators
        self.appearanceSDK = appearanceSDK
    }

    func start() {
        guard pollingTask == nil else {
            return
        }
        refreshVirtualDevices()
        pollingTask = Task { [weak self] in
            while !Task.isCancelled {
                do {
                    try await Task.sleep(for: .seconds(5))
                } catch {
                    return
                }
                guard let self else {
                    return
                }
                self.refreshVirtualDevices()
            }
        }
    }

    func stopPolling() {
        pollingTask?.cancel()
        pollingTask = nil
        diskUsageTask?.cancel()
        diskUsageTask = nil
        lastDiskUsageRefresh = nil
    }

    func refreshVirtualDevices() {
        guard !isLoadingVirtualDevices, deletingNames.isEmpty else {
            return
        }

        let revision = discoveryRevision
        isLoadingVirtualDevices = true
        AppLogger.emulator.debug("Refreshing installed Android virtual devices")

        Task { [weak self] in
            guard let self else {
                return
            }

            let result = await loadVirtualDevices()
            guard !Task.isCancelled else {
                return
            }

            let needsRefresh = revision != discoveryRevision
            if !needsRefresh { apply(result) }
            isLoadingVirtualDevices = false
            if needsRefresh { refreshVirtualDevices() }
        }
    }

    /// Not left to a view: the menu bar needs this while the main window is closed.
    func follow(_ deviceStore: DeviceStore) {
        deviceStore.onDevicesChange = { [weak self] devices, sdk in
            self?.updateRunningStatus(using: devices, sdk: sdk)
        }
    }

    func updateRunningStatus(using devices: [AndroidDevice], sdk: AndroidSDK?) {
        let emulatorDevices = devices.filter { $0.kind == .emulator }
        let hasChanged = connectedEmulatorDevices != emulatorDevices || resolvedSDK != sdk
        connectedEmulatorDevices = emulatorDevices
        resolvedSDK = sdk

        guard hasChanged, status == .ready else {
            return
        }

        refreshRunningStatuses()
    }

    func registerCreatedVirtualDevice(name: String, startAfterCreation: Bool = false) {
        // A discovery started before creation must not remove the new entry or its startup state.
        discoveryRevision = UUID()
        let virtualDevice = AndroidVirtualDevice(name: name)
        if !virtualDevices.contains(where: { $0.name == name }) {
            virtualDevices.append(virtualDevice)
        }
        if startAfterCreation { start(virtualDevice) }
        refreshVirtualDevices()
    }

    /// `onFailure` runs when a start fails, usually some time after this returns.
    func start(
        _ virtualDevice: AndroidVirtualDevice, mode: AndroidEmulatorStartMode = .quickBoot,
        onFailure: @escaping @MainActor () -> Void = {}
    ) {
        guard !deletingNames.contains(virtualDevice.name),
              current(virtualDevice)?.status == .stopped,
              let sdk = resolvedSDK ?? locatedSDK else {
            return
        }
        showFeedback(.startRequested(virtualDevice, mode))
        // Wiping is for an emulator that has trouble, so it takes no chances.
        let customized = mode == .wipeData ? nil : appearanceSDK(sdk)
        launch(virtualDevice, mode: mode, sdk: sdk, customized: customized, onFailure: onFailure)
    }

    private func launch(
        _ virtualDevice: AndroidVirtualDevice,
        mode: AndroidEmulatorStartMode,
        sdk: AndroidSDK,
        customized: AndroidSDK?,
        onFailure: @escaping @MainActor () -> Void
    ) {
        let name = virtualDevice.name
        let attempt = UUID()
        launchAttempts[name] = attempt
        updateStatus(.starting, for: virtualDevice)
        Task { [weak self, emulators] in
            let result = await emulators.startEmulator(name, mode: mode, sdk: sdk, customized: customized)
            guard let self, launchAttempts[name] == attempt else { return }
            launchAttempts[name] = nil
            switch result {
            case .success(let serial):
                // The device list can take a moment longer.
                guard current(virtualDevice)?.status == .starting else { return }
                updateStatus(.running(Self.device(serial: serial, avd: virtualDevice)), for: virtualDevice)
            case .failure(let error):
                await startFailed(virtualDevice, error, mode: mode, sdk: sdk, customized: customized, onFailure: onFailure)
            }
        }
    }

    private func startFailed(
        _ virtualDevice: AndroidVirtualDevice,
        _ error: CommandLineToolError,
        mode: AndroidEmulatorStartMode,
        sdk: AndroidSDK,
        customized: AndroidSDK?,
        onFailure: @escaping @MainActor () -> Void
    ) async {
        let name = virtualDevice.name
        AppLogger.emulator.error("Android Emulator start failed: \(error.code ?? "unknown", privacy: .public)")
        // Only an emulator that is known to have ended can be started again, and not one that was closed.
        if customized != nil, let end = error.earlyEnd, !end.wasUp, !end.needsClearing {
            AppLogger.emulator.notice("Customized emulator failed during startup. Retrying with the stock SDK.")
            launch(virtualDevice, mode: mode, sdk: sdk, customized: nil, onFailure: onFailure)
            return
        }
        if current(virtualDevice)?.status == .starting { updateStatus(.stopped, for: virtualDevice) }
        let failure: AndroidEmulatorFailure
        switch error.code {
        case "EMULATOR_START_FAILED" where error.earlyEnd?.wasUp == true && error.earlyEnd?.needsClearing == false:
            // Somebody closed its window.
            refreshVirtualDevices()
            return
        case "EMULATOR_START_FAILED" where error.earlyEnd != nil:
            let advice = customized == nil ? ""
                : "\n\nIf this keeps happening, restore the emulator’s appearance in Settings → Emulators."
            failure = .launchFailed(await explain(error, for: name) + advice)
        case "EMULATOR_BOOT_TIMEOUT":
            // It goes on by itself, and may be there by now.
            if case .running = current(virtualDevice)?.status { return }
            failure = .blocked("\(name) is taking a long time to start. Check its window; it appears as running when it is ready.")
        // Without a serial it is only on its way, up or down.
        case "EMULATOR_ALREADY_RUNNING" where mode != .quickBoot && !error.isRetryable:
            let missed = mode == .wipeData ? "its data was not wiped" : "it was not cold booted"
            failure = .blocked("\(error.message)\n\nSo \(missed). Stop it, then try again.")
        default:
            failure = .blocked(await explain(error, for: name))
        }
        showFeedback(.failure(failure))
        onFailure()
    }

    /// Until the device list has it.
    private static func device(serial: String, avd: AndroidVirtualDevice) -> AndroidDevice {
        AndroidDevice(
            serial: serial, displayName: avd.name, connectionState: .connected, kind: .emulator,
            model: nil, product: nil, deviceCodeName: nil, transportID: nil,
            avd: avd.path.map { RunningAVD(name: avd.name, path: $0) }
        )
    }

    func requestDelete(_ virtualDevice: AndroidVirtualDevice) {
        guard deletingNames.isEmpty,
              current(virtualDevice)?.status == .stopped else { return }
        deleteConfirmationVirtualDevice = virtualDevice
    }

    func confirmDelete(_ virtualDevice: AndroidVirtualDevice) async {
        deleteConfirmationVirtualDevice = nil
        guard deletingNames.isEmpty,
              current(virtualDevice)?.status == .stopped else {
            deletionError = "The emulator is no longer stopped. Stop it before deleting."
            return
        }
        deletingNames.insert(virtualDevice.name)
        discoveryRevision = UUID()
        defer {
            deletingNames.remove(virtualDevice.name)
            discoveryRevision = UUID()
            refreshVirtualDevices()
        }
        guard let sdk = resolvedSDK ?? locatedSDK else {
            deletionError = "Android SDK not found."
            return
        }
        AppLogger.emulator.info("Deleting stopped Android virtual device")
        // This looks again whether it runs.
        switch await emulators.deleteEmulator(virtualDevice.name, sdk: sdk) {
        case .success:
            virtualDevices.removeAll { $0.name == virtualDevice.name }
        case .failure(let error):
            deletionError = await explain(error, for: virtualDevice.name)
            AppLogger.emulator.error("Emulator deletion failed: \(error.code ?? "unknown", privacy: .public)")
        }
    }

    func requestWipeDataAndStart(_ virtualDevice: AndroidVirtualDevice) {
        guard !deletingNames.contains(virtualDevice.name),
              current(virtualDevice)?.status == .stopped else {
            return
        }
        wipeDataConfirmationVirtualDevice = virtualDevice
    }

    func cancelWipeDataAndStart() {
        wipeDataConfirmationVirtualDevice = nil
    }

    func confirmWipeDataAndStart(_ virtualDevice: AndroidVirtualDevice) {
        wipeDataConfirmationVirtualDevice = nil
        start(virtualDevice, mode: .wipeData)
    }

    func stop(_ virtualDevice: AndroidVirtualDevice) {
        guard case .running(let device) = current(virtualDevice)?.status,
              let sdk = resolvedSDK ?? locatedSDK else {
            return
        }

        // A start that still waits for Android will fail now, which is no news.
        launchAttempts[virtualDevice.name] = nil
        updateStatus(.stopping(device), for: virtualDevice)
        Task { [weak self, emulators] in
            let result = await emulators.stopEmulator(serial: device.serial, sdk: sdk)
            guard let self else { return }
            switch result {
            case .success:
                showFeedback(.stopRequested(virtualDevice))
            case .failure(let error):
                if case .stopping = current(virtualDevice)?.status {
                    updateStatus(.running(device), for: virtualDevice)
                }
                showFeedback(.failure(.blocked(await explain(error, for: virtualDevice.name))))
            }
            refreshRunningStatuses()
        }
    }

    /// The text to show, with the way to clear a leftover if the lease records offer it by now.
    private func explain(_ error: CommandLineToolError, for name: String) async -> String {
        if case .success(let list) = await emulators.virtualDevices(measuresDisk: false),
           let listed = list.first(where: { $0.name == name }) {
            if let index = virtualDevices.firstIndex(where: { $0.name == name }) { virtualDevices[index].lease = listed.lease }
            if listed.lease?.recoverable == true {
                return "\(error.message)\n\nIf nothing is using it, choose Clear Leftover Lease from its menu, then try again."
            }
        }
        return error.message
    }

    func requestClearLease(_ virtualDevice: AndroidVirtualDevice) {
        guard current(virtualDevice)?.lease?.recoverable == true else { return }
        clearLeaseConfirmationVirtualDevice = virtualDevice
    }

    func confirmClearLease(_ virtualDevice: AndroidVirtualDevice) async {
        clearLeaseConfirmationVirtualDevice = nil
        guard let sdk = resolvedSDK ?? locatedSDK else { return }
        switch await emulators.clearLease(of: virtualDevice.name, sdk: sdk) {
        case .success:
            // The refusal that led here no longer applies.
            if feedback?.isSuccess == false { feedback = nil }
            AppLogger.emulator.info("Cleared a leftover emulator lease")
        case .failure(let error):
            showFeedback(.failure(.blocked("\(virtualDevice.name)’s lease was not cleared. \(error.message)")))
        }
        // A list that was read before does not count.
        discoveryRevision = UUID()
        refreshVirtualDevices()
    }

    func windowPresentation(for virtualDevice: AndroidVirtualDevice) -> EmulatorWindowPresentation {
        emulatorWindowPresentations[virtualDevice.name] ?? .unknown
    }

    func revealHostWindow(for virtualDevice: AndroidVirtualDevice) {
        let presentation = windowPresentation(for: virtualDevice)
        let wasActivated: Bool

        switch presentation {
        case .standalone(let processIdentifier):
            wasActivated = EmulatorWindowService.activateStandaloneWindow(
                processIdentifier: processIdentifier
            )
        case .embeddedInAndroidStudio:
            wasActivated = EmulatorWindowService.activateAndroidStudioWindow()
        case .headless, .unknown:
            return
        }

        guard wasActivated else {
            showFeedback(.windowActivationFailed(virtualDevice))
            return
        }
    }

    func clearFeedback(ifMatching feedback: EmulatorFeedback) {
        guard self.feedback == feedback else {
            return
        }
        self.feedback = nil
    }

    private func loadVirtualDevices() async -> Result<[AndroidVirtualDevice], AndroidEmulatorFailure> {
        switch sdkLocator.resolve() {
        case .found(let sdk):
            resolvedSDK = sdk
            return await emulators.virtualDevices(measuresDisk: false).mapError { .listFailed($0.message) }
        case .unavailable(let failure):
            return .failure(.sdkUnavailable(failure))
        }
    }

    private func refreshDiskUsage() {
        let names = Set(virtualDevices.map(\.name))
        guard diskUsageTask == nil else { return }
        let refreshIsDue = lastDiskUsageRefresh.map { Date().timeIntervalSince($0) >= 30 } ?? true
        guard refreshIsDue || !names.isSubset(of: measuredDiskUsageNames) else { return }
        lastDiskUsageRefresh = Date()
        measuredDiskUsageNames = names
        diskUsageTask = Task { [weak self, emulators] in
            let result = await emulators.virtualDevices(measuresDisk: true)
            guard !Task.isCancelled, let self else { return }
            diskUsageTask = nil
            guard case .success(let measured) = result else { return }
            for measured in measured {
                guard let index = virtualDevices.firstIndex(where: { $0.name == measured.name }),
                      virtualDevices[index].diskBytes != measured.diskBytes else { continue }
                virtualDevices[index].diskBytes = measured.diskBytes
            }
        }
    }

    private func apply(_ result: Result<[AndroidVirtualDevice], AndroidEmulatorFailure>) {
        switch result {
        case .success(let listed):
            let known = Dictionary(virtualDevices.map { ($0.name, $0) }) { $1 }
            let updatedDevices = listed.map { listed in
                var updated = listed
                updated.status = known[listed.name]?.status ?? .stopped
                updated.diskBytes = known[listed.name]?.diskBytes
                return updated
            }
            if virtualDevices != updatedDevices {
                virtualDevices = updatedDevices
            }
            if status != .ready {
                status = .ready
            }
            refreshRunningStatuses()
            refreshDiskUsage()
        case .failure(let failure):
            if !virtualDevices.isEmpty {
                virtualDevices = []
            }
            let unavailableStatus = EmulatorDiscoveryStatus.unavailable(failure)
            if status != unavailableStatus {
                status = unavailableStatus
            }
        }
    }

    private func showFeedback(_ feedback: EmulatorFeedback) {
        self.feedback = feedback
        switch feedback {
        case .failure(.launchFailed), .failure(.blocked): return
        default: break
        }
        let timeout: Duration = feedback.isSuccess ? .seconds(4) : .seconds(8)

        Task { [weak self, feedback] in
            try? await Task.sleep(for: timeout)
            self?.clearFeedback(ifMatching: feedback)
        }
    }

    private var locatedSDK: AndroidSDK? {
        guard case .found(let sdk) = sdkLocator.resolve() else {
            return nil
        }
        return sdk
    }

    private func refreshRunningStatuses() {
        guard status == .ready else {
            return
        }

        let refreshID = UUID()
        runningStatusRefreshID = refreshID
        applyRunningStatuses(connectedEmulatorDevices.runningVirtualDevices)
        let windowService = EmulatorWindowService(processRunner: processRunner)

        Task { [weak self] in
            let windowPresentations = await windowService.discoverWindowPresentations()
            guard let self, self.runningStatusRefreshID == refreshID else {
                return
            }
            self.emulatorWindowPresentations = windowPresentations
        }
    }

    private func applyRunningStatuses(_ runningDevices: [String: AndroidDevice]) {
        let updatedDevices = EmulatorVirtualDeviceStatusResolver.reconciledVirtualDevices(
            virtualDevices,
            runningDevices: runningDevices,
            starting: Set(launchAttempts.keys)
        )

        if virtualDevices != updatedDevices {
            virtualDevices = updatedDevices
        }
    }

    private func current(_ virtualDevice: AndroidVirtualDevice) -> AndroidVirtualDevice? {
        virtualDevices.first { $0.id == virtualDevice.id }
    }

    private func updateStatus(_ status: AndroidVirtualDeviceStatus, for virtualDevice: AndroidVirtualDevice) {
        guard let index = virtualDevices.firstIndex(where: { $0.id == virtualDevice.id }),
              virtualDevices[index].status != status else {
            return
        }
        virtualDevices[index].status = status
    }
}
