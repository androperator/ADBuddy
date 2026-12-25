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
        switch (window.avd, device.avd?.path) {
        case let (avd?, current?) where avd != current:
            self = .replaced
        // It has not said yet which AVD it runs, so it may be another one.
        case (_?, nil):
            self = .unavailable
        default:
            self = .usable(device, sdk)
        }
    }
}
