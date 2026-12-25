import Foundation

/// The Android Auto app of a device.
struct AndroidAutoApp: Decodable, Equatable, Sendable {
    /// Nil if it is not installed.
    let version: String?
    /// What a device comes with before Google Play has updated it. It cannot be used.
    let isStub: Bool
    /// Nil if the device does not say.
    let serverRunning: Bool?

    init(version: String?, isStub: Bool = false, serverRunning: Bool? = nil) {
        self.version = version
        self.isStub = isStub
        self.serverRunning = serverRunning
    }

    var isFull: Bool { version != nil && !isStub }
}

struct HeadUnitStatus: Decodable, Equatable, Sendable {
    /// The Desktop Head Unit is in the SDK.
    let installed: Bool
    /// Nil if no device was asked about.
    let androidAuto: AndroidAutoApp?

    init(installed: Bool, androidAuto: AndroidAutoApp? = nil) {
        self.installed = installed
        self.androidAuto = androidAuto
    }
}

enum AndroidAutoPage: String, Sendable {
    case settings
    /// Its page in Google Play.
    case store
}

protocol AndroidAutoRunning: Sendable {
    /// Changes nothing. Without a device it only looks at the SDK.
    func headUnitStatus(device: AndroidDevice?, sdk: AndroidSDK) async -> Result<HeadUnitStatus, CommandLineToolError>
    /// Only once the person at this Mac has accepted the licenses of the Android SDK for it.
    func installHeadUnitAcceptingLicenses(with tools: EmulatorToolchain) async -> Result<Void, CommandLineToolError>
    /// Refused if somebody else has the device, unless the person at this Mac was asked.
    func open(
        _ page: AndroidAutoPage, on device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool
    ) async -> Result<Void, CommandLineToolError>
    /// Returns once the head unit is closed, with a warning if something was left behind. Cancel
    /// the task to close it. Refused as `open` is.
    func runHeadUnit(
        device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool, onStarted: @escaping @MainActor @Sendable () -> Void
    ) async -> Result<String?, CommandLineToolError>
}
