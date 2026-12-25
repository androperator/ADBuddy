import Foundation

public enum ADBuddySharedPreferences {
    // Keep the original preferences domain so upgrades retain settings.
    public static let suiteName = "com.clawperator.adbuddy"

    public static let emulatorNodePathKey = "emulatorNodePath"
    public static let emulatorJavaHomeKey = "emulatorJavaHome"

    public static func userDefaults(
        bundleIdentifier: String? = Bundle.main.bundleIdentifier,
        suiteName: String = ADBuddySharedPreferences.suiteName
    ) -> UserDefaults {
        // Legacy builds used this domain as their bundle identifier. They must
        // use standard defaults rather than opening their own domain as a
        // suite. Renamed builds open the legacy suite.
        if bundleIdentifier == suiteName {
            return .standard
        }

        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            fatalError("Could not open ADBuddy shared preferences.")
        }
        return userDefaults
    }
}
