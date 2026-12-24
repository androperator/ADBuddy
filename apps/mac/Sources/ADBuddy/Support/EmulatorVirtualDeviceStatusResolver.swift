import Foundation

enum EmulatorVirtualDeviceStatusResolver {
    static func displayName(
        for device: AndroidDevice,
        among virtualDevices: [AndroidVirtualDevice]
    ) -> String {
        guard let virtualDevice = virtualDevices.first(where: {
            $0.status.runningDevice?.serial == device.serial
        }) else {
            return device.displayName
        }

        return virtualDevice.name
    }

    static func reconciledVirtualDevices(
        _ virtualDevices: [AndroidVirtualDevice],
        runningDevices: [String: AndroidDevice],
        starting: Set<String> = []
    ) -> [AndroidVirtualDevice] {
        virtualDevices.map { virtualDevice in
            var updated = virtualDevice
            switch (virtualDevice.status, runningDevices[virtualDevice.name]) {
            case (.stopping, _?), (.starting, nil): break
            case (_, let device?): updated.status = .running(device)
            // After one that ended, another start can still be under way.
            case (_, nil): updated.status = starting.contains(virtualDevice.name) ? .starting : .stopped
            }
            return updated
        }
    }
}
