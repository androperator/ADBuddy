enum DroidSimProfileName {
    static func displayName(for profile: String) -> String {
        switch profile {
        case "auto":
            "Automotive"
        case "phone-small":
            "Small Phone"
        case "tv":
            "TV"
        case "wear":
            "Wear OS"
        case "phone", "foldable", "tablet":
            profile.capitalized
        default:
            profile
        }
    }
}
