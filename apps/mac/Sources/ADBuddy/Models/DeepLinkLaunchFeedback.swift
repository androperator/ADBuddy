import ADBuddyCore

enum DeepLinkLaunchFeedback: Equatable {
    case success(AndroidDeepLink, deviceName: String)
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
            "Link Opened"
        case .failure:
            "Could Not Open Link"
        }
    }

    var detail: String {
        switch self {
        case .success(let link, let deviceName):
            "\(link.uri) opened on \(deviceName)."
        case .failure(let message):
            message
        }
    }
}
