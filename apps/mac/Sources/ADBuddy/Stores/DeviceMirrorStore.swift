import AppKit
import Observation

/// What to do about a device that somebody else has leased.
enum LeasedMirrorChoice {
    case viewOnly
    case continueAnyway
    case cancel
}

@MainActor
@Observable
final class DeviceMirrorStore {
    private(set) var activeSerials: Set<String> = []
    @ObservationIgnored private var tasks: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private var processIdentifiers: [String: Int32] = [:]
    @ObservationIgnored private var isShuttingDown = false
    private let backend: any DeviceMirroring
    private let activate: (Int32) -> Void
    private let askAboutLease: (String, String) -> LeasedMirrorChoice
    private let reportFailure: (String) -> Void

    init(
        backend: any DeviceMirroring = CommandLineTool(),
        activate: @escaping (Int32) -> Void = { pid in
            NSRunningApplication(processIdentifier: pid)?.activate(options: [])
        },
        askAboutLease: @escaping (String, String) -> LeasedMirrorChoice = { deviceName, reason in
            let alert = NSAlert()
            alert.messageText = "“\(deviceName)” May Be in Use"
            alert.informativeText = "\(reason)\n\nClicking and typing in the mirror could disturb that work."
            alert.addButton(withTitle: "View Only")
            alert.addButton(withTitle: "Continue Anyway")
            alert.addButton(withTitle: "Cancel")
            NSApp.activate(ignoringOtherApps: true)
            return switch alert.runModal() {
            case .alertFirstButtonReturn: .viewOnly
            case .alertSecondButtonReturn: .continueAnyway
            default: .cancel
            }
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
        tasks[device.serial] = Task { [weak self, backend] in
            var access = MirrorAccess.control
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
            }
            guard let self else { return }
            finish(device)
            switch result {
            case .success:
                AppLogger.mirroring.info("Device mirror closed")
            case let .failure(error):
                AppLogger.mirroring.error("Device mirror failed: \(error.message, privacy: .public)")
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
