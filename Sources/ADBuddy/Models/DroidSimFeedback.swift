import Foundation

enum DroidSimFeedback: Equatable {
    case openRequested(String)
    case stopped(String)
    case failure(DroidSimFailure)

    var isSuccess: Bool {
        if case .failure = self { return false }
        return true
    }

    var title: String {
        switch self {
        case .openRequested:
            "Opening App in DroidSim"
        case .stopped:
            "DroidSim App Stopped"
        case .failure(let failure):
            failure.title
        }
    }

    var detail: String {
        switch self {
        case .openRequested(let name):
            "\(name) opens in its own window."
        case .stopped(let name):
            "\(name) was closed."
        case .failure(let failure):
            failure.detail
        }
    }
}
