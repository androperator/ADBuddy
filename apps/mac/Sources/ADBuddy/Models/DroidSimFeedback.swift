import ADBuddyCore

enum DroidSimFeedback: Equatable {
    case openRequested(String)
    case stopped(String)
    case notOpened(CommandLineToolError)
    case notListed(CommandLineToolError)
    case notStopped(CommandLineToolError)

    var isSuccess: Bool {
        switch self {
        case .openRequested, .stopped: true
        case .notOpened, .notListed, .notStopped: false
        }
    }

    var title: String {
        switch self {
        case .openRequested:
            "Opening App in DroidSim"
        case .stopped:
            "DroidSim App Stopped"
        case .notOpened(let error) where error.code == "DROIDSIM_NOT_SET_UP":
            "DroidSim Is Not Available"
        case .notOpened(let error) where error.code == "DROIDSIM_ALREADY_OPEN":
            "App Is Already Open in DroidSim"
        case .notOpened:
            "Could Not Open App in DroidSim"
        case .notListed:
            "DroidSim App Is Not Listed"
        case .notStopped:
            "Could Not Stop DroidSim App"
        }
    }

    var detail: String {
        switch self {
        case .openRequested(let name):
            "\(name) opens in its own window."
        case .stopped(let name):
            "\(name) was closed."
        case .notOpened(let error), .notListed(let error), .notStopped(let error):
            error.message
        }
    }
}
