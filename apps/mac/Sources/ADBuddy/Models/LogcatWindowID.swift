import Foundation

/// A window belongs to one device. Emulators use the same serials again, so it also has the AVD.
struct LogcatWindowID: Codable, Hashable, Sendable {
    let serial: String
    /// The folder of the AVD, once the emulator has said which one it runs.
    let avd: String?

    init(serial: String, avd: String? = nil) {
        self.serial = serial
        self.avd = avd
    }

    init(_ device: AndroidDevice) {
        self.init(serial: device.serial, avd: device.avd?.path)
    }
}
