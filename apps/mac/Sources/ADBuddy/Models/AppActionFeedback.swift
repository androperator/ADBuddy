import Foundation
import ADBuddyCore

enum AppActionFeedback: Equatable {
    case success(AndroidAppAction, AndroidForegroundApplication)
    case failure(String)

    var isSuccess: Bool {
        if case .success = self {
            return true
        }
        return false
    }

    var title: String {
        switch self {
        case .success(let action, _):
            "\(action.displayName) Completed"
        case .failure:
            "App Action Failed"
        }
    }

    var detail: String {
        switch self {
        case .success(let action, let app):
            "\(action.completedDescription) \(app.packageID)."
        case .failure(let message):
            message
        }
    }
}

struct ForegroundAppUninstallRequest: Equatable, Identifiable {
    let device: AndroidDevice
    let application: AndroidForegroundApplication

    var id: String {
        "\(device.serial)-\(application.packageID)"
    }
}
