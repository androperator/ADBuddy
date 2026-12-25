import Foundation

struct DroidSimOpening: Equatable, Identifiable {
    static let defaultProfile = "phone"

    enum State: Equatable {
        case opening
        case opened
        case failed(String)
    }

    let id = UUID()
    let profile: String
    var state = State.opening
}
