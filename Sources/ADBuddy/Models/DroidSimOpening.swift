struct DroidSimOpening: Equatable {
    enum State: Equatable {
        case opening
        case opened
        case failed(String)
    }

    let profile: String
    var instance: String?
    var state = State.opening
}
