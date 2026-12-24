import ADBuddyCore

enum DeviceSettingFeedback: Equatable {
    case success(AndroidDeviceSettingAction, deviceName: String)
    case failure(String)

    var isSuccess: Bool {
        if case .success = self {
            return true
        }
        return false
    }

    var title: String {
        switch self {
        case .success:
            "Device Setting Updated"
        case .failure:
            "Could Not Update Device Setting"
        }
    }

    var detail: String {
        switch self {
        case .success(let action, let deviceName):
            "\(action.completedDescription) on \(deviceName)."
        case .failure(let message):
            message
        }
    }
}
