import ADBuddyCore
import Foundation
import Observation

/// Android Auto in a window, for one device at a time.
@MainActor
@Observable
final class DesktopHeadUnitStore {
    /// What the person chose, whether or not it is still there.
    private(set) var selected: AndroidDevice?
    private var available: [AndroidDevice] = []
    /// Whether anybody or anything has selected one yet, or none.
    @ObservationIgnored private var hasSelected = false
    /// What the last check could not do. The next one that can takes it away.
    @ObservationIgnored private var checkProblem: String?
    /// Whether the SDK has the Desktop Head Unit. Nil until that is known.
    private(set) var isInstalled: Bool?
    /// What the selected device has. Nil until that is known.
    private(set) var app: AndroidAutoApp?
    private(set) var isChecking = false
    private(set) var isInstalling = false
    private(set) var isOpening = false
    private(set) var activeSerial: String?
    private(set) var message: String?
    private(set) var connectionEnded = false
    @ObservationIgnored private var checkID = UUID()
    @ObservationIgnored private var hasStarted = false
    @ObservationIgnored private var isShuttingDown = false
    @ObservationIgnored private var session: Task<Void, Never>?
    @ObservationIgnored private var installation: Task<Void, Never>?
    private let backend: any AndroidAutoRunning
    private let leaseQuestion: LeaseQuestion

    init(
        backend: any AndroidAutoRunning = CommandLineTool(),
        leaseQuestion: LeaseQuestion = LeaseQuestion(harm: "Android Auto could disturb that work.")
    ) {
        self.backend = backend
        self.leaseQuestion = leaseQuestion
    }

    private static let noSDK = "Locate an Android SDK in Settings before using Android Auto."

    /// The selected device, as it is connected now.
    var device: AndroidDevice? { DeviceSelection.current(selected, in: available) }

    /// Selects the first device that comes, but never another one for a device that left.
    func use(_ devices: [AndroidDevice]) {
        available = devices
        if !hasSelected, let first = devices.first { selectDevice(first) }
    }

    func selectDevice(_ device: AndroidDevice?) {
        guard activeSerial == nil else { return }
        hasSelected = true
        let isSame = self.device?.id == device?.id && (selected == nil) == (device == nil)
        selected = device
        guard !isSame else { return }
        forgetCheck()
        app = nil
        message = nil
        connectionEnded = false
    }

    /// The answer to a check that still runs is not used.
    private func forgetCheck() {
        checkID = UUID()
        isChecking = false
    }

    /// Looks at the SDK and the selected device, if it is there. Unless `clearMessage`, an earlier message stays.
    func check(sdk: AndroidSDK?, clearMessage: Bool = true) async {
        guard activeSerial == nil, !isInstalling else { return }
        forgetCheck()
        app = nil
        if clearMessage {
            message = nil
            connectionEnded = false
        }
        guard let sdk else {
            isInstalled = nil
            message = message ?? Self.noSDK
            return
        }
        let id = checkID
        let device = device
        isChecking = true
        defer { if checkID == id { isChecking = false } }
        let result = await backend.headUnitStatus(device: device, sdk: sdk)
        guard checkID == id, !Task.isCancelled else { return }
        switch result {
        case let .success(status):
            use(status)
            if let checkProblem, message == checkProblem { message = nil }
            checkProblem = nil
        case let .failure(error):
            if message == nil { checkProblem = error.message }
            message = message ?? error.message
            guard device != nil else { return }
            // The device may be the problem, and the SDK can be asked about without it.
            let sdkOnly = await backend.headUnitStatus(device: nil, sdk: sdk)
            guard checkID == id, !Task.isCancelled, case let .success(status) = sdkOnly else { return }
            use(status)
        }
    }

    private func use(_ status: HeadUnitStatus) {
        isInstalled = status.installed
        app = status.androidAuto
    }

    /// Only once the person has accepted the licenses.
    func installAcceptingLicenses(sdk: AndroidSDK?, javaHome: String) {
        guard !isInstalling, activeSerial == nil, !isShuttingDown else { return }
        message = nil
        guard let sdk else { return message = Self.noSDK }
        forgetCheck()
        isInstalling = true
        installation = Task {
            let result = await backend.installHeadUnitAcceptingLicenses(with: .init(sdk: sdk, javaHome: javaHome))
            isInstalling = false
            installation = nil
            guard !Task.isCancelled else { return }
            switch result {
            case .success:
                AppLogger.emulator.info("Installed the Desktop Head Unit")
                isInstalled = true
                await check(sdk: sdk)
            case let .failure(error):
                message = error.message
            }
        }
    }

    func open(_ page: AndroidAutoPage, sdk: AndroidSDK?) {
        guard let device, let sdk, activeSerial == nil, !isOpening, !isShuttingDown else { return }
        isOpening = true
        message = nil
        Task {
            defer { isOpening = false }
            let result = await leaseQuestion.asking(
                about: device, while: { !isShuttingDown }
            ) { [backend] despiteLease in
                await backend.open(page, on: device, sdk: sdk, despiteLease: despiteLease)
            }
            guard self.device?.id == device.id else { return }
            if case let .failure(error) = result { message = error.message }
        }
    }

    func start(sdk: AndroidSDK?) {
        guard let device, !isInstalling, !isOpening, activeSerial == nil, !isShuttingDown else { return }
        forgetCheck()
        message = nil
        connectionEnded = false
        guard let sdk else { return message = Self.noSDK }
        activeSerial = device.serial
        hasStarted = false
        session = Task {
            let problem = await run(on: device, sdk: sdk)
            // Whatever was left behind is worth knowing after Stop too.
            message = problem
            activeSerial = nil
            session = nil
        }
    }

    /// Returns once the head unit is closed, with what the person should know.
    private func run(on device: AndroidDevice, sdk: AndroidSDK) async -> String? {
        switch await backend.headUnitStatus(device: device, sdk: sdk) {
        case let .failure(error): return Task.isCancelled ? nil : error.message
        case let .success(status):
            use(status)
            guard !Task.isCancelled else { return nil }
            guard status.installed else { return "The Desktop Head Unit is not installed." }
            let app = status.androidAuto ?? .init(version: nil)
            guard app.canStart else { return app.guidance }
        }
        AppLogger.emulator.info("Starting the Desktop Head Unit")
        let result = await leaseQuestion.asking(
            about: device, while: { !isShuttingDown }
        ) { [backend] despiteLease in
            await backend.runHeadUnit(device: device, sdk: sdk, despiteLease: despiteLease) { [weak self] in
                self?.hasStarted = true
            }
        }
        guard let result else { return nil }
        connectionEnded = hasStarted && !Task.isCancelled
        switch result {
        case let .success(warning):
            let ended = Task.isCancelled ? nil
                : "The Desktop Head Unit closed or disconnected. Check the device and its head unit server before trying again."
            let parts = [ended, warning].compactMap(\.self)
            return parts.isEmpty ? nil : parts.joined(separator: "\n\n")
        case let .failure(error):
            AppLogger.emulator.error("The Desktop Head Unit failed: \(error.code ?? error.message, privacy: .public)")
            return Task.isCancelled ? nil : error.message
        }
    }

    func stop() { session?.cancel() }

    func stopAll() async {
        isShuttingDown = true
        installation?.cancel()
        session?.cancel()
        await installation?.value
        await session?.value
    }
}

extension AndroidAutoApp {
    /// Not knowing whether the server runs is no reason to refuse.
    var canStart: Bool { isFull && serverRunning != false }

    var guidance: String {
        if !isFull {
            return "Install or update Android Auto from Google Play on this device. Google Play emulators require signing in first; the preinstalled stub cannot run Android Auto."
        }
        return "Open Android Auto settings, enable developer mode by tapping Version ten times, then choose Start head unit server from the menu. Enable Add new cars and keep the device unlocked."
    }
}
