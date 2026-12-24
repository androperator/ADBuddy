import ADBuddyCore
import Foundation
import Observation

@MainActor
@Observable
final class AppPreferences {
    private enum Key {
        static let automaticallyCopyMedia = "automaticallyCopyMedia"
        static let legacyAutomaticallyCopyScreenshots = "automaticallyCopyScreenshots"
        static let revealMediaInFinder = "revealMediaInFinder"
        static let showInMenuBar = "showInMenuBar"
        static let showSuccessFeedbackBanners = "showSuccessFeedbackBanners"
        static let logcatColors = "logcatColors"
        static let logcatTablePreferences = "logcatTablePreferences"
        static let deepLinkLauncherEnabled = "deepLinkLauncherEnabled"
    }

    var emulatorHelperPath: String { didSet { userDefaults.set(emulatorHelperPath, forKey: ADBuddySharedPreferences.emulatorHelperPathKey) } }
    var emulatorNodePath: String { didSet { userDefaults.set(emulatorNodePath, forKey: ADBuddySharedPreferences.emulatorNodePathKey) } }
    var emulatorJavaHome: String { didSet { userDefaults.set(emulatorJavaHome, forKey: ADBuddySharedPreferences.emulatorJavaHomeKey) } }
    var emulatorHelperConfiguration: EmulatorHelperConfiguration {
        EmulatorHelperConfiguration(helperPath: emulatorHelperPath, nodePath: emulatorNodePath, javaHome: emulatorJavaHome)
    }

    // MARK: Capture settings, which `adbuddy` keeps

    private var capture: CaptureSettings
    /// Why they could not be read or saved. What was chosen still counts until the app quits, and
    /// goes along with the next change.
    private(set) var captureSettingsProblem: String?
    @ObservationIgnored private var savedCapture = CaptureSettings()
    @ObservationIgnored private var unsavedChanges: [(inout CaptureSettings) -> Void] = []
    @ObservationIgnored private var lastSave: Task<Void, Never>?
    private let captureSettings: CaptureSettingsKeeping

    var screenshotDirectory: URL {
        get { capture.folder.map { URL(fileURLWithPath: $0, isDirectory: true) } ?? defaultScreenshotDirectory }
        set { change { $0.folder = newValue.path } }
    }

    var screenshotAddsFrame: Bool {
        get { capture.screenshot.frame }
        set { change { $0.screenshot.frame = newValue } }
    }

    var screenshotAlsoSavesOriginal: Bool {
        get { capture.screenshot.keepOriginal }
        set { change { $0.screenshot.keepOriginal = newValue } }
    }

    var screenshotAlsoSavesFiftyPercentCopy: Bool {
        get { capture.screenshot.halfSize }
        set { change { $0.screenshot.halfSize = newValue } }
    }

    var screenshotOverlaysDeviceDetails: Bool {
        get { capture.screenshot.label }
        set { change { $0.screenshot.label = newValue } }
    }

    var screenRecordingAddsFrame: Bool {
        get { capture.recording.frame }
        set { change { $0.recording.frame = newValue } }
    }

    var screenRecordingOptions: ScreenRecordingOptions {
        get {
            ScreenRecordingOptions(
                bitRateMegabitsPerSecond: capture.recording.bitRate,
                resolution: ScreenRecordingResolution(rawValue: capture.recording.scale) ?? .native,
                showsTaps: capture.recording.showTaps
            )
        }
        set {
            change {
                $0.recording.bitRate = newValue.bitRateMegabitsPerSecond
                $0.recording.scale = newValue.resolution.rawValue
                $0.recording.showTaps = newValue.showsTaps
            }
        }
    }

    private let userDefaults: UserDefaults
    private let defaultScreenshotDirectory: URL

    var automaticallyCopyMedia: Bool {
        didSet {
            userDefaults.set(automaticallyCopyMedia, forKey: Key.automaticallyCopyMedia)
        }
    }

    var revealMediaInFinder: Bool {
        didSet {
            userDefaults.set(revealMediaInFinder, forKey: Key.revealMediaInFinder)
        }
    }

    var showInMenuBar: Bool {
        didSet {
            userDefaults.set(showInMenuBar, forKey: Key.showInMenuBar)
        }
    }

    var showSuccessFeedbackBanners: Bool {
        didSet {
            userDefaults.set(showSuccessFeedbackBanners, forKey: Key.showSuccessFeedbackBanners)
        }
    }

    var isDeepLinkLauncherEnabled: Bool {
        didSet {
            userDefaults.set(isDeepLinkLauncherEnabled, forKey: Key.deepLinkLauncherEnabled)
        }
    }

    private(set) var logcatColors: [LogcatPriority: LogcatColorComponents] {
        didSet {
            guard let encodedColors = try? JSONEncoder().encode(logcatColors) else {
                return
            }
            userDefaults.set(encodedColors, forKey: Key.logcatColors)
        }
    }

    private(set) var logcatTablePreferences: LogcatTablePreferences {
        didSet {
            guard let encodedPreferences = try? JSONEncoder().encode(logcatTablePreferences) else {
                return
            }
            userDefaults.set(encodedPreferences, forKey: Key.logcatTablePreferences)
        }
    }

    init(
        userDefaults: UserDefaults = ADBuddySharedPreferences.userDefaults(),
        captureSettings: CaptureSettingsKeeping = CommandLineTool(),
        defaultScreenshotDirectory: URL = FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Screenshots", isDirectory: true)
    ) {
        self.userDefaults = userDefaults
        self.defaultScreenshotDirectory = defaultScreenshotDirectory

        self.captureSettings = captureSettings
        let earlier = EarlierCaptureSettings(userDefaults: userDefaults)
        var capture = CaptureSettings()
        earlier.apply(to: &capture)
        self.capture = capture
        unsavedChanges = [earlier.apply]

        if let savedValue = userDefaults.object(forKey: Key.automaticallyCopyMedia) as? Bool {
            automaticallyCopyMedia = savedValue
        } else if let legacyValue = userDefaults.object(
            forKey: Key.legacyAutomaticallyCopyScreenshots
        ) as? Bool {
            automaticallyCopyMedia = legacyValue
            userDefaults.set(legacyValue, forKey: Key.automaticallyCopyMedia)
        } else {
            automaticallyCopyMedia = true
        }
        revealMediaInFinder = userDefaults.object(forKey: Key.revealMediaInFinder) as? Bool ?? false
        showInMenuBar = userDefaults.object(forKey: Key.showInMenuBar) as? Bool ?? true
        showSuccessFeedbackBanners = userDefaults.object(forKey: Key.showSuccessFeedbackBanners) as? Bool ?? false
        emulatorHelperPath = userDefaults.string(forKey: ADBuddySharedPreferences.emulatorHelperPathKey) ?? ""
        emulatorNodePath = userDefaults.string(forKey: ADBuddySharedPreferences.emulatorNodePathKey) ?? ""
        emulatorJavaHome = userDefaults.string(forKey: ADBuddySharedPreferences.emulatorJavaHomeKey) ?? ""
        isDeepLinkLauncherEnabled = userDefaults.object(forKey: Key.deepLinkLauncherEnabled) as? Bool ?? false
        logcatColors = Self.loadLogcatColors(from: userDefaults) ?? LogcatPriority.defaultColors
        logcatTablePreferences = Self.loadLogcatTablePreferences(from: userDefaults)
            ?? LogcatTablePreferences()
    }

    /// Gets the settings, and saves what is not saved yet. For when the app starts.
    func syncCaptureSettings() {
        let earlier = lastSave
        lastSave = Task {
            await earlier?.value
            let changes = unsavedChanges.count
            let options = capture.changes(from: savedCapture)
            let answer = options.isEmpty
                ? await captureSettings.captureSettings()
                : await captureSettings.changeCaptureSettings(options)
            switch answer {
            case let .success(settings):
                savedCapture = settings
                unsavedChanges.removeFirst(changes)
                capture = unsavedChanges.reduce(into: settings) { $1(&$0) }
                captureSettingsProblem = nil
                EarlierCaptureSettings(userDefaults: userDefaults).remove()
            case let .failure(error):
                captureSettingsProblem = error.message
                AppLogger.settings.error("Capture settings: \(error.code ?? "failed", privacy: .public)")
            }
        }
    }

    /// Returns once everything that was changed is saved, could not be, or takes too long.
    func captureSettingsAreSaved(atMost limit: Duration = .seconds(5)) async {
        guard let lastSave else { return }
        let isDone = Milestone()
        Task {
            await lastSave.value
            isDone.reach()
        }
        if await !isDone.wait(atMost: limit) {
            AppLogger.settings.error("Saving the capture settings took too long")
        }
    }

    private func change(_ change: @escaping (inout CaptureSettings) -> Void) {
        let old = capture
        change(&capture)
        guard capture != old else { return }
        unsavedChanges.append(change)
        syncCaptureSettings()
    }

    func setLogcatColor(_ color: LogcatColorComponents, for priority: LogcatPriority) {
        logcatColors[priority] = color
    }

    func resetLogcatColors() {
        logcatColors = LogcatPriority.defaultColors
    }

    func setLogcatMessageWrapping(_ wrapsMessages: Bool) {
        updateLogcatTablePreferences { preferences in
            preferences.wrapsMessages = wrapsMessages
        }
    }

    func setLogcatColumnVisibility(_ isVisible: Bool, for column: LogcatTableColumn) {
        updateLogcatTablePreferences { preferences in
            preferences.setColumnVisibility(isVisible, for: column)
        }
    }

    func setLogcatColumnOrder(_ columns: [LogcatTableColumn]) {
        updateLogcatTablePreferences { preferences in
            preferences.setColumnOrder(columns)
        }
    }

    func setLogcatColumnWidths(_ widths: [LogcatTableColumn: CGFloat]) {
        updateLogcatTablePreferences { preferences in
            preferences.setColumnWidths(widths)
        }
    }

    private static func loadLogcatColors(from userDefaults: UserDefaults) -> [LogcatPriority: LogcatColorComponents]? {
        guard let data = userDefaults.data(forKey: Key.logcatColors),
              let colors = try? JSONDecoder().decode([LogcatPriority: LogcatColorComponents].self, from: data),
              Set(colors.keys) == Set(LogcatPriority.allCases) else {
            return nil
        }
        return colors
    }

    private func updateLogcatTablePreferences(
        _ update: (inout LogcatTablePreferences) -> Void
    ) {
        var updatedPreferences = logcatTablePreferences
        update(&updatedPreferences)
        updatedPreferences = updatedPreferences.normalized()
        guard updatedPreferences != logcatTablePreferences else {
            return
        }
        logcatTablePreferences = updatedPreferences
    }

    private static func loadLogcatTablePreferences(
        from userDefaults: UserDefaults
    ) -> LogcatTablePreferences? {
        guard let data = userDefaults.data(forKey: Key.logcatTablePreferences),
              let preferences = try? JSONDecoder().decode(LogcatTablePreferences.self, from: data) else {
            return nil
        }
        return preferences.normalized()
    }
}

/// Where the app kept its capture settings before `adbuddy` did. The first save takes them over.
private struct EarlierCaptureSettings {
    let userDefaults: UserDefaults

    private static let folder = "screenshotDirectoryPath"
    private static let switches: [(String, WritableKeyPath<CaptureSettings, Bool> & Sendable)] = [
        ("screenshotAddsFrame", \.screenshot.frame),
        ("screenshotAlsoSavesOriginal", \.screenshot.keepOriginal),
        ("screenshotAlsoSavesFiftyPercentCopy", \.screenshot.halfSize),
        ("screenshotOverlaysDeviceDetails", \.screenshot.label),
        ("screenRecordingShowsTaps", \.recording.showTaps),
        ("screenRecordingAddsFrame", \.recording.frame),
    ]
    private static let bitRate = "screenRecordingBitRateMegabitsPerSecond"
    private static let scale = "screenRecordingResolutionPercentage"

    /// Leaves out what `adbuddy` would refuse.
    func apply(to settings: inout CaptureSettings) {
        if let path = userDefaults.string(forKey: Self.folder), path.hasPrefix("/") { settings.folder = path }
        for (key, place) in Self.switches {
            if let isOn = userDefaults.object(forKey: key) as? Bool { settings[keyPath: place] = isOn }
        }
        if let rate = userDefaults.object(forKey: Self.bitRate) as? Int, (1...200).contains(rate) {
            settings.recording.bitRate = rate
        }
        if let scale = userDefaults.object(forKey: Self.scale) as? Int, ScreenRecordingResolution(rawValue: scale) != nil {
            settings.recording.scale = scale
        }
    }

    func remove() {
        for key in Self.switches.map(\.0) + [Self.folder, Self.bitRate, Self.scale] {
            userDefaults.removeObject(forKey: key)
        }
    }
}
