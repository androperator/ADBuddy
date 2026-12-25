import Foundation

/// The Android Auto app of a device.
public struct AndroidAutoApp: Decodable, Equatable, Sendable {
    /// Nil if it is not installed.
    public let version: String?
    /// What a device comes with before Google Play has updated it. It cannot be used.
    public let isStub: Bool
    /// Nil if the device does not say.
    public let serverRunning: Bool?

    public init(version: String?, isStub: Bool = false, serverRunning: Bool? = nil) {
        self.version = version
        self.isStub = isStub
        self.serverRunning = serverRunning
    }

    public var isFull: Bool { version != nil && !isStub }
}

public struct HeadUnitStatus: Decodable, Equatable, Sendable {
    /// The Desktop Head Unit is in the SDK.
    public let installed: Bool
    /// Nil if no device was asked about.
    public let androidAuto: AndroidAutoApp?

    public init(installed: Bool, androidAuto: AndroidAutoApp? = nil) {
        self.installed = installed
        self.androidAuto = androidAuto
    }
}

public enum AndroidAutoPage: String, Sendable {
    case settings
    /// Its page in Google Play.
    case store
}

public protocol AndroidAutoRunning: Sendable {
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
