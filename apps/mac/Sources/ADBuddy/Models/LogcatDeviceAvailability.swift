import Foundation

/// What became of the device that a Logcat window belongs to.
enum LogcatDeviceAvailability: Equatable, Sendable {
    case unavailable
    /// Another emulator has its serial now.
    case replaced
    case usable(AndroidDevice, AndroidSDK)

    init(_ window: LogcatWindowID, among devices: [AndroidDevice], sdk: AndroidSDK?) {
        guard let device = devices.first(where: { $0.serial == window.serial }), device.isUsable, let sdk else {
            self = .unavailable
            return
        }
        if let avd = window.avd, let current = device.avd?.path, avd != current {
            self = .replaced
        } else {
            self = .usable(device, sdk)
        }
    }
}
