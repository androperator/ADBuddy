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

@MainActor
@Observable
final class EmulatorStore {
    private let sdkLocator: AndroidSDKLocator
    private let processRunner: any ProcessRunning
    private let applicationLauncher: any ApplicationProcessLaunching
    private let appearanceSDK: (AndroidSDK) -> AndroidSDK?
    private var pollingTask: Task<Void, Never>?
    private var diskUsageTask: Task<Void, Never>?
    private var lastDiskUsageRefresh: Date?
    private var measuredDiskUsageNames: Set<String> = []
    private(set) var diskUsageBytes: [String: UInt64] = [:]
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
    private var launchAttempts: [String: UUID] = [:]
    var wipeDataConfirmationVirtualDevice: AndroidVirtualDevice?

    init(
        sdkLocator: AndroidSDKLocator = AndroidSDKLocator(),
        processRunner: any ProcessRunning = ProcessRunner(),
        applicationLauncher: any ApplicationProcessLaunching = ApplicationProcessLauncher(),
        appearanceSDK: @escaping (AndroidSDK) -> AndroidSDK? = { sdk in
            guard let appearance = try? EmulatorAppearanceSDK(stock: sdk), appearance.isEnabled else { return nil }
            return appearance.sdk
        }
    ) {
        self.sdkLocator = sdkLocator
        self.processRunner = processRunner
        self.applicationLauncher = applicationLauncher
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

    func start(_ virtualDevice: AndroidVirtualDevice, mode: AndroidEmulatorStartMode = .quickBoot) {
        guard !deletingNames.contains(virtualDevice.name),
              virtualDevices.first(where: { $0.id == virtualDevice.id })?.status == .stopped,
              let sdk = resolvedSDK ?? locatedSDK else {
            return
        }

        updateStatus(.starting, for: virtualDevice)
        let privateSDK = mode == .wipeData ? nil : appearanceSDK(sdk)
        launch(virtualDevice, mode: mode, sdk: privateSDK ?? sdk, fallback: privateSDK == nil ? nil : sdk)
    }

    private func launch(
        _ virtualDevice: AndroidVirtualDevice,
        mode: AndroidEmulatorStartMode,
        sdk: AndroidSDK,
        fallback: AndroidSDK?
    ) {
        let service = emulatorService(using: sdk)
        let attempt = UUID()
        launchAttempts[virtualDevice.name] = attempt
        let result = service.start(virtualDevice, mode: mode) { [weak self] exitStatus, standardError in
            Task { @MainActor in
                self?.handleLaunchExit(
                    virtualDevice, attempt: attempt, exitStatus: exitStatus,
                    standardError: standardError, mode: mode, fallback: fallback
                )
            }
        }
        switch result {
        case .launched:
            showFeedback(.startRequested(virtualDevice, mode))
        case .failure where fallback != nil:
            if let fallback { launch(virtualDevice, mode: mode, sdk: fallback, fallback: nil) }
        case .failure(let failure):
            launchAttempts[virtualDevice.name] = nil
            updateStatus(.stopped, for: virtualDevice)
            showFeedback(.failure(failure))
        }
    }

    private func handleLaunchExit(
        _ virtualDevice: AndroidVirtualDevice,
        attempt: UUID,
        exitStatus: Int32,
        standardError: String,
        mode: AndroidEmulatorStartMode,
        fallback: AndroidSDK?
    ) {
        guard launchAttempts[virtualDevice.name] == attempt else { return }
        launchAttempts[virtualDevice.name] = nil
        guard virtualDevices.first(where: { $0.id == virtualDevice.id })?.status == .starting else { return }

        if exitStatus != 0, let fallback {
            AppLogger.emulator.notice("Customized emulator failed during startup. Retrying with the stock SDK.")
            launch(virtualDevice, mode: mode, sdk: fallback, fallback: nil)
            return
        }

        updateStatus(.stopped, for: virtualDevice)
        AppLogger.emulator.error("Android Emulator exited during startup with status \(exitStatus)")
        let lines = standardError.split(whereSeparator: \.isNewline)
        let cause: String
        let missingLibrary = lines.first(where: { $0.contains("Library not loaded:") })
        let nodeBinary = lines.first(where: { $0.contains("Referenced from:") && $0.hasSuffix("/bin/node") })
        let nodeLaunchError = lines.first(where: { $0.hasPrefix("Could not prepare named emulator using Node.js:") })
        if (missingLibrary != nil && nodeBinary != nil) || nodeLaunchError != nil {
            let diagnostic = nodeLaunchError ?? missingLibrary
            cause = """
            Emulator Tweaks could not start Node.js. In Settings → Emulator, select a working Node executable and use Repair… in the Emulator Tweaks preview, or choose Restore Original.

            \(diagnostic?.trimmingCharacters(in: .whitespaces) ?? "")
            """
        } else if lines.contains(where: { $0.contains("Emulator naming configuration is missing or invalid") }) {
            cause = "The SDK appearance launcher has lost its configuration or backup. Reinstall Android Emulator in Android Studio’s SDK Manager to restore stock launches."
        } else {
            let diagnostic = standardError.trimmingCharacters(in: .whitespacesAndNewlines)
            cause = diagnostic.isEmpty ? "The emulator exited before connecting to ADB." : String(diagnostic.suffix(800))
        }
        showFeedback(.failure(.launchFailed("\(virtualDevice.name) exited with status \(exitStatus).\n\n\(cause)")))
    }

    func requestDelete(_ virtualDevice: AndroidVirtualDevice) {
        guard deletingNames.isEmpty,
              virtualDevices.first(where: { $0.id == virtualDevice.id })?.status == .stopped else { return }
        deleteConfirmationVirtualDevice = virtualDevice
    }

    func confirmDelete(_ virtualDevice: AndroidVirtualDevice, configuration: EmulatorHelperConfiguration) async {
        deleteConfirmationVirtualDevice = nil
        guard deletingNames.isEmpty,
              virtualDevices.first(where: { $0.id == virtualDevice.id })?.status == .stopped else {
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
        do {
            guard let sdk = resolvedSDK ?? locatedSDK else { throw EmulatorCreationError("Android SDK not found.") }
            let service = EmulatorCreationService(invocation: try EmulatorHelperInvocation.resolve(configuration: configuration, sdk: sdk))
            _ = try await service.check(requiresCatalogs: false)
            // The helper rechecks live ADB state and refuses running/offline AVDs.
            AppLogger.emulator.info("Deleting stopped Android virtual device")
            try await service.delete(name: virtualDevice.name)
            virtualDevices.removeAll { $0.name == virtualDevice.name }
        } catch {
            deletionError = error.localizedDescription
            AppLogger.emulator.error("Emulator deletion failed")
        }
    }

    func requestWipeDataAndStart(_ virtualDevice: AndroidVirtualDevice) {
        guard !deletingNames.contains(virtualDevice.name),
              virtualDevices.first(where: { $0.id == virtualDevice.id })?.status == .stopped else {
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
        guard case .running(let device) = virtualDevices.first(where: { $0.id == virtualDevice.id })?.status,
              let sdk = resolvedSDK ?? locatedSDK else {
            return
        }

        updateStatus(.stopping(device), for: virtualDevice)
        let service = emulatorService(using: sdk)
        Task { [weak self] in
            let result = await service.stop(device)
            guard let self,
                  case .stopping = self.virtualDevices.first(where: { $0.id == virtualDevice.id })?.status else {
                return
            }

            switch result {
            case .stopped:
                self.showFeedback(.stopRequested(virtualDevice))
            case .failure(let failure):
                self.updateStatus(.running(device), for: virtualDevice)
                self.showFeedback(.failure(failure))
            }
        }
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

    private func loadVirtualDevices() async -> AndroidEmulatorVirtualDeviceListResult {
        switch sdkLocator.resolve() {
        case .found(let sdk):
            resolvedSDK = sdk
            let service = emulatorService(using: sdk)
            return await service.listVirtualDevices()
        case .unavailable(let failure):
            return .failure(.sdkUnavailable(failure))
        }
    }

    private func refreshDiskUsage() {
        let names = Set(virtualDevices.map(\.name))
        diskUsageBytes = diskUsageBytes.filter { names.contains($0.key) }
        guard diskUsageTask == nil else { return }
        measuredDiskUsageNames.formIntersection(names)
        let hasNewDevices = !names.isSubset(of: measuredDiskUsageNames)
        let refreshIsDue = lastDiskUsageRefresh.map { Date().timeIntervalSince($0) >= 30 } ?? true
        guard hasNewDevices || refreshIsDue else { return }
        lastDiskUsageRefresh = Date()
        diskUsageTask = Task { [weak self] in
            let service = AndroidVirtualDeviceDiskUsageService()
            for name in names.sorted() {
                guard !Task.isCancelled else { break }
                let bytes = await service.allocatedBytes(for: name)
                guard !Task.isCancelled else { break }
                guard let self, self.virtualDevices.contains(where: { $0.name == name }) else { continue }
                self.diskUsageBytes[name] = bytes
                self.measuredDiskUsageNames.insert(name)
            }
            self?.diskUsageTask = nil
        }
    }

    private func apply(_ result: AndroidEmulatorVirtualDeviceListResult) {
        switch result {
        case .success(let virtualDevices):
            let currentDevices = Dictionary(uniqueKeysWithValues: self.virtualDevices.map { ($0.id, $0) })
            let deviceDetailsService = resolvedSDK.map {
                AndroidVirtualDeviceDetailsService(sdkRootPath: $0.rootPath)
            }
            let updatedDevices = virtualDevices.map { virtualDevice in
                AndroidVirtualDevice(
                    name: virtualDevice.name,
                    status: currentDevices[virtualDevice.id]?.status ?? .stopped,
                    deviceDetails: deviceDetailsService?.details(for: virtualDevice)
                        ?? currentDevices[virtualDevice.id]?.deviceDetails
                )
            }
            if self.virtualDevices != updatedDevices {
                self.virtualDevices = updatedDevices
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
        if case .failure(.launchFailed) = feedback { return }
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

    private func emulatorService(using sdk: AndroidSDK) -> AndroidEmulatorService {
        AndroidEmulatorService(
            sdk: sdk,
            processRunner: processRunner,
            applicationLauncher: applicationLauncher
        )
    }

    private func refreshRunningStatuses() {
        guard status == .ready, let sdk = resolvedSDK else {
            return
        }

        let refreshID = UUID()
        runningStatusRefreshID = refreshID
        let service = emulatorService(using: sdk)
        let emulatorDevices = connectedEmulatorDevices
        let windowService = EmulatorWindowService(processRunner: processRunner)

        Task { [weak self] in
            let runningDevices = await service.runningVirtualDevices(in: emulatorDevices)
            let windowPresentations = await windowService.discoverWindowPresentations()
            guard let self, self.runningStatusRefreshID == refreshID else {
                return
            }
            self.applyRunningStatuses(runningDevices)
            self.emulatorWindowPresentations = windowPresentations
        }
    }

    private func applyRunningStatuses(_ runningDevices: [String: AndroidDevice]) {
        for name in runningDevices.keys {
            launchAttempts[name] = nil
        }
        let updatedDevices = EmulatorVirtualDeviceStatusResolver.reconciledVirtualDevices(
            virtualDevices,
            runningDevices: runningDevices
        )

        if virtualDevices != updatedDevices {
            virtualDevices = updatedDevices
        }
    }

    private func updateStatus(_ status: AndroidVirtualDeviceStatus, for virtualDevice: AndroidVirtualDevice) {
        guard let index = virtualDevices.firstIndex(where: { $0.id == virtualDevice.id }),
              virtualDevices[index].status != status else {
            return
        }
        virtualDevices[index].status = status
    }
}
