import Foundation
import SwiftUI

struct AndroidDevice: Equatable, Identifiable, Sendable {
    let serial: String
    let displayName: String
    let connectionState: DeviceConnectionState
    let kind: AndroidDeviceKind
    let model: String?
    let product: String?
    let deviceCodeName: String?
    let transportID: String?
    /// Which AVD an emulator runs, once it has said so.
    let avd: RunningAVD?
    /// The DroidSim instance behind this unit, when its ADB endpoint names one.
    let droidSimInstance: String?

    init(
        serial: String,
        displayName: String,
        connectionState: DeviceConnectionState,
        kind: AndroidDeviceKind,
        model: String?,
        product: String?,
        deviceCodeName: String?,
        transportID: String?,
        avd: RunningAVD? = nil,
        droidSimInstance: String? = nil
    ) {
        self.serial = serial
        self.displayName = displayName
        self.connectionState = connectionState
        self.kind = kind
        self.model = model
        self.product = product
        self.deviceCodeName = deviceCodeName
        self.transportID = transportID
        self.avd = avd
        self.droidSimInstance = droidSimInstance
    }

    /// A connection to a device. Emulators use the same serials again, but never this pair, unless
    /// the adb server restarts.
    struct ID: Hashable, Sendable {
        let serial: String
        let transportID: String?
    }

    var id: ID {
        ID(serial: serial, transportID: transportID)
    }

    var isUsable: Bool {
        connectionState.isUsable
    }

    /// DroidSim runs one app without Android's system services, so most
    /// ADB shell actions are unsupported or hang there.
    var supportsSystemActions: Bool {
        isUsable && kind != .droidSim
    }

    var menuTitle: String {
        displayName.count <= 30 ? displayName : String(displayName.prefix(27)) + "..."
    }
}

/// The AVD behind a running emulator.
struct RunningAVD: Equatable, Sendable {
    let name: String
    let path: String

    init(name: String, path: String) {
        self.name = name
        self.path = path
    }
}

extension [AndroidDevice] {
    /// The ready emulators, by the name of the AVD each one runs.
    var runningVirtualDevices: [String: AndroidDevice] {
        let running = filter { $0.kind == .emulator && $0.isUsable }
        return Dictionary(running.compactMap { device in device.avd.map { ($0.name, device) } }) { $1 }
    }
}

enum AndroidDeviceKind: Equatable, Sendable {
    case physical
    case emulator
    case droidSim

    var symbolName: String {
        switch self {
        case .physical:
            "cable.connector"
        case .emulator:
            "laptopcomputer"
        case .droidSim:
            "macwindow"
        }
    }
}

enum DeviceConnectionState: Equatable, Sendable {
    case connected
    case unauthorized
    case offline
    case bootloader
    case recovery
    case sideload
    case unknown(String)

    init(adbValue: String) {
        switch adbValue.lowercased() {
        case "device":
            self = .connected
        case "unauthorized":
            self = .unauthorized
        case "offline":
            self = .offline
        case "bootloader":
            self = .bootloader
        case "recovery":
            self = .recovery
        case "sideload":
            self = .sideload
        default:
            self = .unknown(adbValue)
        }
    }

    var isUsable: Bool {
        if case .connected = self {
            return true
        }
        return false
    }

    var displayName: String {
        switch self {
        case .connected:
            "Connected"
        case .unauthorized:
            "Unauthorized"
        case .offline:
            "Offline"
        case .bootloader:
            "Bootloader"
        case .recovery:
            "Recovery"
        case .sideload:
            "Sideload"
        case .unknown(let value):
            value.isEmpty ? "Unknown" : value.capitalized
        }
    }

    var tint: Color {
        switch self {
        case .connected:
            .green
        case .unauthorized, .offline:
            .orange
        case .bootloader, .recovery, .sideload, .unknown:
            .secondary
        }
    }
}
