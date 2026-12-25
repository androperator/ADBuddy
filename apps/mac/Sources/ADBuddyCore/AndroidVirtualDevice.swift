import Foundation

public struct AndroidVirtualDevice: Identifiable, Equatable, Sendable {
    public let name: String
    public var status: AndroidVirtualDeviceStatus
    public var deviceDetails: AndroidDeviceDetails?
    /// Its folder. Nil until the list has it.
    public var path: String?
    /// Nil if nobody has it.
    public var lease: EmulatorLease?
    /// The room it takes on the disk, once that was measured.
    public var diskBytes: UInt64?

    public init(
        name: String,
        status: AndroidVirtualDeviceStatus = .stopped,
        deviceDetails: AndroidDeviceDetails? = nil,
        path: String? = nil,
        lease: EmulatorLease? = nil,
        diskBytes: UInt64? = nil
    ) {
        self.name = name
        self.status = status
        self.deviceDetails = deviceDetails
        self.path = path
        self.lease = lease
        self.diskBytes = diskBytes
    }

    public var id: String {
        name
    }
}

public enum AndroidVirtualDeviceStatus: Equatable, Sendable {
    case stopped
    case starting
    case running(AndroidDevice)
    case stopping(AndroidDevice)

    public var runningDevice: AndroidDevice? {
        switch self {
        case .running(let device), .stopping(let device):
            device
        case .stopped, .starting:
            nil
        }
    }
}

public enum AndroidEmulatorStartMode: Equatable, Sendable {
    case quickBoot
    case coldBoot
    case wipeData

    public var displayName: String {
        switch self {
        case .quickBoot:
            "Start"
        case .coldBoot:
            "Cold Boot"
        case .wipeData:
            "Wipe Data and Start"
        }
    }
}

public typealias VirtualDeviceListResult = Result<[AndroidVirtualDevice], CommandLineToolError>

/// How the app lists, starts, stops and deletes emulators. `adbuddy` makes every decision about
/// leases, under their lock.
public protocol EmulatorControlling: Sendable {
    /// Every AVD, as if it were stopped. Measuring the disk has to look at all their files.
    func virtualDevices(measuresDisk: Bool) async -> VirtualDeviceListResult
    /// Returns once Android is up, with the emulator's serial. `customized` has another copy of the
    /// emulator to run.
    func startEmulator(
        _ name: String, mode: AndroidEmulatorStartMode, sdk: AndroidSDK, customized: AndroidSDK?
    ) async -> Result<String, CommandLineToolError>
    /// Returns once it is gone.
    func stopEmulator(serial: String, sdk: AndroidSDK) async -> Result<Void, CommandLineToolError>
    func deleteEmulator(_ name: String, sdk: AndroidSDK) async -> Result<Void, CommandLineToolError>
    /// Ends whatever an expired lease or unfinished start left behind. Refused if it is in use.
    func clearLease(of name: String, sdk: AndroidSDK) async -> Result<Void, CommandLineToolError>
}
