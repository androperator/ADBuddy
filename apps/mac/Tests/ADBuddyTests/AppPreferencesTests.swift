import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class AppPreferencesTests: XCTestCase {
    func testEmulatorHelperOverridesPersist() throws {
        let suite = "EmulatorPreferencesTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let preferences = AppPreferences(userDefaults: defaults)
        XCTAssertEqual(preferences.emulatorHelperPath, "")
        preferences.emulatorHelperPath = "/emulator"
        preferences.emulatorNodePath = "/node"
        preferences.emulatorJavaHome = "/java"
        let restored = AppPreferences(userDefaults: defaults)
        XCTAssertEqual(restored.emulatorHelperConfiguration.helperPath, "/emulator")
        XCTAssertEqual(restored.emulatorHelperConfiguration.nodePath, "/node")
        XCTAssertEqual(restored.emulatorHelperConfiguration.javaHome, "/java")
    }

    func testAutomaticallyCopyMediaDefaultsToTrueAndPersistsChanges() {
        let suiteName = "AppPreferencesTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let fallbackDirectory = URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        let preferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: fallbackDirectory
        )

        XCTAssertTrue(preferences.automaticallyCopyMedia)

        preferences.automaticallyCopyMedia = false

        let reloadedPreferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: fallbackDirectory
        )
        XCTAssertFalse(reloadedPreferences.automaticallyCopyMedia)
    }

    func testAutomaticallyCopyMediaMigratesTheExistingScreenshotPreference() {
        let suiteName = "AppPreferencesTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        userDefaults.set(false, forKey: "automaticallyCopyScreenshots")

        let preferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        )

        XCTAssertFalse(preferences.automaticallyCopyMedia)
        XCTAssertEqual(userDefaults.object(forKey: "automaticallyCopyMedia") as? Bool, false)
    }

    func testRevealMediaInFinderDefaultsToFalseAndPersistsChanges() {
        let suiteName = "AppPreferencesTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let fallbackDirectory = URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        let preferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: fallbackDirectory
        )

        XCTAssertFalse(preferences.revealMediaInFinder)

        preferences.revealMediaInFinder = true

        let reloadedPreferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: fallbackDirectory
        )
        XCTAssertTrue(reloadedPreferences.revealMediaInFinder)
    }

    func testShowInMenuBarDefaultsToTrueAndPersistsChanges() {
        let suiteName = "AppPreferencesTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let fallbackDirectory = URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        let preferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: fallbackDirectory
        )

        XCTAssertTrue(preferences.showInMenuBar)

        preferences.showInMenuBar = false

        let reloadedPreferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: fallbackDirectory
        )

        XCTAssertFalse(reloadedPreferences.showInMenuBar)
    }

    func testShowSuccessFeedbackBannersDefaultsToFalseAndPersistsChanges() {
        let suiteName = "AppPreferencesTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let fallbackDirectory = URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        let preferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: fallbackDirectory
        )

        XCTAssertFalse(preferences.showSuccessFeedbackBanners)

        preferences.showSuccessFeedbackBanners = true

        let reloadedPreferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: fallbackDirectory
        )

        XCTAssertTrue(reloadedPreferences.showSuccessFeedbackBanners)
    }

    func testDeepLinkLauncherIsDisabledByDefaultAndPersistsChanges() {
        let suiteName = "AppPreferencesTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let preferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        )

        XCTAssertFalse(preferences.isDeepLinkLauncherEnabled)

        preferences.isDeepLinkLauncherEnabled = true

        let reloadedPreferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        )
        XCTAssertTrue(reloadedPreferences.isDeepLinkLauncherEnabled)
    }

    func testLogcatColorsUseDefaultsPersistChangesAndReset() {
        let suiteName = "AppPreferencesTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let preferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        )
        let customDebug = LogcatColorComponents(red: 0.1, green: 0.2, blue: 0.3)

        XCTAssertEqual(preferences.logcatColors, LogcatPriority.defaultColors)
        XCTAssertEqual(
            preferences.logcatColors[.verbose],
            LogcatColorComponents(red: 0.48, green: 0.49, blue: 0.51)
        )
        XCTAssertEqual(
            preferences.logcatColors[.assert],
            LogcatColorComponents(red: 0.55, green: 0.10, blue: 0.12)
        )
        preferences.setLogcatColor(customDebug, for: .debug)

        let reloadedPreferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        )
        XCTAssertEqual(reloadedPreferences.logcatColors[.debug], customDebug)

        reloadedPreferences.resetLogcatColors()
        XCTAssertEqual(reloadedPreferences.logcatColors, LogcatPriority.defaultColors)
    }

    func testLogcatColorsFallBackToDefaultsWhenTheStoredDataIsInvalid() {
        let suiteName = "AppPreferencesTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        userDefaults.set(Data("not valid color data".utf8), forKey: "logcatColors")

        let preferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        )

        XCTAssertEqual(preferences.logcatColors, LogcatPriority.defaultColors)
    }

    func testLogcatTablePreferencesPersistAcrossAppSessions() {
        let suiteName = "AppPreferencesTests.\(UUID().uuidString)"
        guard let userDefaults = UserDefaults(suiteName: suiteName) else {
            return XCTFail("Could not create isolated user defaults")
        }
        defer {
            userDefaults.removePersistentDomain(forName: suiteName)
        }

        let preferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        )
        let expectedOrder: [LogcatTableColumn] = [
            .message,
            .tag,
            .time,
            .level,
            .applicationID,
            .processID,
            .threadID,
        ]

        XCTAssertEqual(preferences.logcatTablePreferences, LogcatTablePreferences())

        preferences.setLogcatMessageWrapping(true)
        preferences.setLogcatColumnVisibility(true, for: .applicationID)
        preferences.setLogcatColumnVisibility(true, for: .processID)
        preferences.setLogcatColumnVisibility(false, for: .tag)
        preferences.setLogcatColumnOrder(expectedOrder)
        preferences.setLogcatColumnWidths([
            .message: 640,
            .tag: 180,
        ])

        let reloadedPreferences = AppPreferences(
            userDefaults: userDefaults,
            defaultScreenshotDirectory: URL(fileURLWithPath: "/tmp/default-screenshots", isDirectory: true)
        )

        XCTAssertTrue(reloadedPreferences.logcatTablePreferences.wrapsMessages)
        XCTAssertTrue(reloadedPreferences.logcatTablePreferences.showsApplicationID)
        XCTAssertTrue(reloadedPreferences.logcatTablePreferences.showsProcessID)
        XCTAssertFalse(reloadedPreferences.logcatTablePreferences.showsTag)
        XCTAssertEqual(reloadedPreferences.logcatTablePreferences.orderedColumns, expectedOrder)
        XCTAssertEqual(reloadedPreferences.logcatTablePreferences.width(for: .message), 640)
        XCTAssertEqual(reloadedPreferences.logcatTablePreferences.width(for: .tag), 180)
    }

    // MARK: Capture settings

    private func makeDefaults() throws -> UserDefaults {
        let suite = "AppPreferencesTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        addTeardownBlock { UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite) }
        return defaults
    }

    func testCaptureSettingsAreSavedAndReadByTheCommand() async throws {
        let file = SettingsFile()
        let defaults = try makeDefaults()
        let usual = URL(fileURLWithPath: "/usual", isDirectory: true)
        let preferences = AppPreferences(userDefaults: defaults, captureSettings: file, defaultScreenshotDirectory: usual)
        preferences.syncCaptureSettings()
        await preferences.captureSettingsAreSaved()
        XCTAssertEqual(preferences.screenshotDirectory, usual)
        XCTAssertEqual(preferences.screenRecordingOptions, .default)

        preferences.screenshotDirectory = URL(fileURLWithPath: "/shots", isDirectory: true)
        preferences.screenshotAddsFrame = true
        preferences.screenshotAddsFrame = true
        preferences.screenshotAlsoSavesOriginal = true
        preferences.screenshotAlsoSavesFiftyPercentCopy = true
        preferences.screenshotOverlaysDeviceDetails = true
        preferences.screenRecordingAddsFrame = true
        preferences.screenRecordingOptions = .init(bitRateMegabitsPerSecond: 12, resolution: .fiftyPercent, showsTaps: true)
        XCTAssertEqual(preferences.screenRecordingOptions.bitRateMegabitsPerSecond, 12, "It counts at once")
        await preferences.captureSettingsAreSaved()

        let next = AppPreferences(userDefaults: defaults, captureSettings: file, defaultScreenshotDirectory: usual)
        next.syncCaptureSettings()
        await next.captureSettingsAreSaved()
        for it in [preferences, next] {
            XCTAssertEqual(it.screenshotDirectory.path, "/shots")
            XCTAssertTrue(it.screenshotAddsFrame && it.screenshotAlsoSavesOriginal && it.screenshotAlsoSavesFiftyPercentCopy)
            XCTAssertTrue(it.screenshotOverlaysDeviceDetails && it.screenRecordingAddsFrame)
            XCTAssertEqual(it.screenRecordingOptions, .init(bitRateMegabitsPerSecond: 12, resolution: .fiftyPercent, showsTaps: true))
        }
        let taps = await file.changes.filter { $0.contains("--recording-show-taps=on") }
        XCTAssertEqual(taps.count, 1, "What is saved is not sent again")
    }

    func testWhatAnAgentChangedIsKeptAndShown() async throws {
        let file = SettingsFile()
        let preferences = AppPreferences(userDefaults: try makeDefaults(), captureSettings: file)
        preferences.syncCaptureSettings()
        await preferences.captureSettingsAreSaved()
        await file.set { $0.folder = "/agent" }
        preferences.screenshotAddsFrame = true
        await preferences.captureSettingsAreSaved()
        XCTAssertEqual(preferences.screenshotDirectory.path, "/agent")
        let settings = await file.settings
        XCTAssertEqual(settings.folder, "/agent")
        XCTAssertTrue(settings.screenshot.frame)
    }

    /// Quitting waits for a save, but not for a command that hangs.
    func testWaitsForASaveButNotForever() async throws {
        let file = SettingsFile()
        let preferences = AppPreferences(userDefaults: try makeDefaults(), captureSettings: file)
        await file.hold()
        preferences.screenshotAddsFrame = true
        await file.waitUntilAsked()
        await preferences.captureSettingsAreSaved(atMost: .milliseconds(50))
        XCTAssertTrue(preferences.screenshotAddsFrame)
        let releasing = Task {
            try? await Task.sleep(for: .milliseconds(100))
            await file.release()
        }
        await preferences.captureSettingsAreSaved()
        await releasing.value
        let saved = await file.settings
        XCTAssertTrue(saved.screenshot.frame)
    }

    /// The first answer comes while there is something newer.
    func testAnAnswerDoesNotUndoWhatWasChangedMeanwhile() async throws {
        let file = SettingsFile()
        await file.set { $0.folder = "/agent" }
        let preferences = AppPreferences(userDefaults: try makeDefaults(), captureSettings: file)
        await file.hold()
        preferences.syncCaptureSettings()
        await file.waitUntilAsked()
        preferences.screenshotAddsFrame = true
        await file.release()
        await preferences.captureSettingsAreSaved()
        XCTAssertTrue(preferences.screenshotAddsFrame)
        XCTAssertEqual(preferences.screenshotDirectory.path, "/agent")
        let settings = await file.settings
        XCTAssertEqual(settings.folder, "/agent")
    }

    func testTakesOverWhatAnEarlierVersionSaved() async throws {
        let defaults = try makeDefaults()
        let earlier: [String: Any] = [
            "screenshotDirectoryPath": "/old", "screenshotAddsFrame": true, "screenshotAlsoSavesOriginal": true,
            "screenshotAlsoSavesFiftyPercentCopy": true, "screenshotOverlaysDeviceDetails": true,
            "screenRecordingBitRateMegabitsPerSecond": 12, "screenRecordingResolutionPercentage": 50,
            "screenRecordingShowsTaps": true, "screenRecordingAddsFrame": true,
        ]
        for (key, value) in earlier { defaults.set(value, forKey: key) }
        let file = SettingsFile()
        await file.fail(true)
        let preferences = AppPreferences(userDefaults: defaults, captureSettings: file)
        XCTAssertEqual(preferences.screenshotDirectory.path, "/old", "Before the command has answered")
        preferences.syncCaptureSettings()
        await preferences.captureSettingsAreSaved()
        XCTAssertEqual(preferences.captureSettingsProblem, "The disk is full.")
        XCTAssertEqual(earlier.keys.filter { defaults.object(forKey: $0) == nil }, [], "Nothing is lost")

        // The next change takes them along.
        await file.fail(false)
        preferences.screenshotAlsoSavesOriginal = false
        await preferences.captureSettingsAreSaved()
        XCTAssertNil(preferences.captureSettingsProblem)
        var expected = CaptureSettings()
        expected.folder = "/old"
        expected.screenshot = .init(frame: true, keepOriginal: false, halfSize: true, label: true)
        expected.recording = .init(bitRate: 12, scale: 50, showTaps: true, frame: true)
        let settings = await file.settings
        XCTAssertEqual(settings, expected)
        XCTAssertEqual(preferences.screenshotDirectory.path, "/old")
        XCTAssertEqual(earlier.keys.filter { defaults.object(forKey: $0) != nil }, [], "They are not taken over twice")
    }

    func testLeavesOutWhatTheCommandWouldRefuse() async throws {
        let defaults = try makeDefaults()
        defaults.set("shots", forKey: "screenshotDirectoryPath")
        defaults.set(900, forKey: "screenRecordingBitRateMegabitsPerSecond")
        defaults.set(33, forKey: "screenRecordingResolutionPercentage")
        defaults.set(true, forKey: "screenRecordingShowsTaps")
        let file = SettingsFile()
        let preferences = AppPreferences(userDefaults: defaults, captureSettings: file)
        preferences.syncCaptureSettings()
        await preferences.captureSettingsAreSaved()
        let changes = await file.changes
        XCTAssertEqual(changes, [["--recording-show-taps=on"]])
    }
}

/// What the command does with its file.
actor SettingsFile: CaptureSettingsKeeping {
    private(set) var settings = CaptureSettings()
    private(set) var changes: [[String]] = []
    private var fails = false
    private var isHeld = false
    private var isAsked = false

    func set(_ change: @Sendable (inout CaptureSettings) -> Void) { change(&settings) }
    func fail(_ fails: Bool) { self.fails = fails }
    func hold() { isHeld = true }
    func release() { isHeld = false }
    func waitUntilAsked() async {
        while !isAsked { try? await Task.sleep(for: .milliseconds(1)) }
    }

    func captureSettings() async -> CaptureSettingsResult { await answer() }

    func changeCaptureSettings(_ options: [String]) async -> CaptureSettingsResult {
        await waitWhileHeld()
        if !fails {
            changes.append(options)
            for option in options {
                let parts = option.split(separator: "=", maxSplits: 1).map(String.init)
                let (name, value) = (parts[0], parts[1])
                switch name {
                case "--folder": settings.folder = value == "default" ? nil : value
                case "--screenshot-frame": settings.screenshot.frame = value == "on"
                case "--screenshot-keep-original": settings.screenshot.keepOriginal = value == "on"
                case "--screenshot-half-size": settings.screenshot.halfSize = value == "on"
                case "--screenshot-label": settings.screenshot.label = value == "on"
                case "--recording-bit-rate": settings.recording.bitRate = Int(value)!
                case "--recording-scale": settings.recording.scale = Int(value)!
                case "--recording-show-taps": settings.recording.showTaps = value == "on"
                case "--recording-frame": settings.recording.frame = value == "on"
                default: XCTFail("There is no \(name)")
                }
            }
        }
        return await answer()
    }

    private func waitWhileHeld() async {
        isAsked = true
        while isHeld { try? await Task.sleep(for: .milliseconds(1)) }
    }

    private func answer() async -> CaptureSettingsResult {
        await waitWhileHeld()
        return fails ? .failure(.init(code: "SETTINGS_NOT_SAVED", message: "The disk is full.")) : .success(settings)
    }
}
