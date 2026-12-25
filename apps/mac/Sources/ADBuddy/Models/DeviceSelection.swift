import ADBuddyCore

/// Which devices a sheet has selected while devices come and go.
///
/// It goes by connection. Another emulator with the same serial is not what the person chose.
enum DeviceSelection {
    /// The first one only if nobody asked for another.
    static func initial(preferred: AndroidDevice.ID?, in devices: [AndroidDevice]) -> AndroidDevice.ID? {
        guard let preferred else { return devices.first?.id }
        return devices.first { $0.id == preferred }?.id
    }

    /// Nothing takes the place of a device that left.
    static func updated(_ selected: Set<AndroidDevice.ID>, in devices: [AndroidDevice]) -> Set<AndroidDevice.ID> {
        selected.intersection(devices.map(\.id))
    }

    /// The device that the person chose, if it is there. A phone keeps its serial when it is plugged
    /// in again. An emulator's serial goes to the next one, and so can a network address.
    static func current(_ chosen: AndroidDevice?, in devices: [AndroidDevice]) -> AndroidDevice? {
        guard let chosen else { return nil }
        return devices.first { $0.id == chosen.id }
            ?? devices.first { $0.serial == chosen.serial && $0.kind == .physical && chosen.kind == .physical && !$0.serial.contains(":") }
    }
}
