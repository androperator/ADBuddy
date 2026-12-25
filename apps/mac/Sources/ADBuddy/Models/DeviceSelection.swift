import ADBuddyCore

/// Which devices a sheet has selected while devices come and go.
///
/// It goes by connection. Another emulator with the same serial is not what the person chose.
enum DeviceSelection {
    static func initial(preferred: AndroidDevice.ID?, in devices: [AndroidDevice]) -> AndroidDevice.ID? {
        devices.first { $0.id == preferred }?.id ?? devices.first?.id
    }

    /// Never selects a device that nobody chose.
    static func updated(
        _ selected: Set<AndroidDevice.ID>, preferred: AndroidDevice.ID?, in devices: [AndroidDevice]
    ) -> Set<AndroidDevice.ID> {
        let present = Set(devices.map(\.id))
        let left = selected.intersection(present)
        guard left.isEmpty, let preferred, present.contains(preferred) else { return left }
        return [preferred]
    }
}
