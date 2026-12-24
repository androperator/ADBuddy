import AppKit
import Observation

@MainActor
@Observable
final class DeviceMirrorStore {
    private(set) var activeSerials: Set<String> = []
    @ObservationIgnored private var tasks: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private var processIdentifiers: [String: Int32] = [:]
    @ObservationIgnored private var isShuttingDown = false
    private let backend: any DeviceMirroring
    private let deviceList: any DeviceListing
    private let activate: (Int32) -> Void
    private let askAboutLease: (String, String) -> LeasedDeviceChoice
    private let reportFailure: (String) -> Void

    init(
        backend: any DeviceMirroring = CommandLineTool(),
        deviceList: any DeviceListing = CommandLineTool(),
        activate: @escaping (Int32) -> Void = { pid in
            NSRunningApplication(processIdentifier: pid)?.activate(options: [])
        },
        askAboutLease: @escaping (String, String) -> LeasedDeviceChoice = { deviceName, reason in
            LeasedDeviceChoice.ask(
                about: deviceName, reason: reason, viewOnly: "View Only",
                harm: "Clicking and typing in the mirror could disturb that work."
            )
        },
        reportFailure: @escaping (String) -> Void = { message in
            let alert = NSAlert()
            alert.messageText = "Could Not Mirror Device"
            alert.informativeText = message
            alert.alertStyle = .warning
            NSApp.activate(ignoringOtherApps: true)
            alert.runModal()
        }
    ) {
        self.backend = backend
        self.deviceList = deviceList
        self.activate = activate
        self.askAboutLease = askAboutLease
        self.reportFailure = reportFailure
    }

    func open(device: AndroidDevice, sdk: AndroidSDK?) {
        guard !isShuttingDown else { return }
        if activeSerials.contains(device.serial) {
            if let pid = processIdentifiers[device.serial] { activate(pid) }
            return
        }
        guard device.isUsable, let sdk else {
            reportFailure("\(device.displayName) is unavailable. Check its ADB connection and authorization.")
            return
        }
        activeSerials.insert(device.serial)
        AppLogger.mirroring.info("Opening device mirror")
        tasks[device.serial] = Task { [weak self, backend, deviceList] in
            var access = DeviceAccess.control
            var result = MirrorResult.success(())
            while true {
                result = await backend.mirror(device: device.serial, sdk: sdk, access: access) { [weak self] pid in
                    self?.processIdentifiers[device.serial] = pid
                }
                guard let self, !isShuttingDown else { return }
                processIdentifiers[device.serial] = nil
                guard access == .control, case let .failure(error) = result, error.isAboutLease else { break }
                switch askAboutLease(device.displayName, error.message) {
                case .viewOnly: access = .viewOnly
                case .continueAnyway: access = .controlDespiteLease
                case .cancel:
                    finish(device)
                    return
                }
                if let problem = await deviceList.problem(with: device, sdk: sdk) {
                    result = .failure(problem)
                    break
                }
                guard !isShuttingDown else { return }
            }
            guard let self else { return }
            finish(device)
            switch result {
            case .success:
                AppLogger.mirroring.info("Device mirror closed")
            case let .failure(error):
                AppLogger.mirroring.error("Device mirror failed: \(error.code ?? error.message, privacy: .public)")
                reportFailure("\(device.displayName): mirroring ended. Check the device connection and try again.\n\n\(error.message)")
            }
        }
    }

    private func finish(_ device: AndroidDevice) {
        activeSerials.remove(device.serial)
        processIdentifiers[device.serial] = nil
        tasks[device.serial] = nil
    }

    func stopAll() async {
        isShuttingDown = true
        let pending = Array(tasks.values)
        for task in pending { task.cancel() }
        for task in pending { await task.value }
        activeSerials = []
        processIdentifiers = [:]
        tasks = [:]
    }
}
