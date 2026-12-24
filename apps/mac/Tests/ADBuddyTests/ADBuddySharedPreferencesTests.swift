import Foundation
import XCTest
@testable import ADBuddyCore

final class ADBuddySharedPreferencesTests: XCTestCase {
    func testLegacyBundleUsesStandardDefaults() {
        let userDefaults = ADBuddySharedPreferences.userDefaults(
            bundleIdentifier: ADBuddySharedPreferences.suiteName
        )

        XCTAssertTrue(userDefaults === UserDefaults.standard)
    }

    func testRenamedAppKeepsTheExistingPreferences() {
        let suiteName = "ADBuddySharedPreferencesTests.\(UUID().uuidString)"
        let legacyDefaults = UserDefaults(suiteName: suiteName)!
        defer { legacyDefaults.removePersistentDomain(forName: suiteName) }
        legacyDefaults.set("/java", forKey: ADBuddySharedPreferences.emulatorJavaHomeKey)

        let appDefaults = ADBuddySharedPreferences.userDefaults(
            bundleIdentifier: "com.androperator.adbuddy", suiteName: suiteName
        )
        XCTAssertFalse(appDefaults === UserDefaults.standard)
        XCTAssertEqual(ADBuddySharedPreferences.emulatorHelperConfiguration(userDefaults: appDefaults).javaHome, "/java")
    }
}
