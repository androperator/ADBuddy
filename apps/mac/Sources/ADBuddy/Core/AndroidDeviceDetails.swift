import Foundation

struct AndroidDeviceDetails: Equatable, Sendable {
    let androidVersion: String
    let apiLevel: String
    let screen: AndroidDeviceScreen?
    let languageIdentifier: String?
    let displays: [AndroidDeviceDisplay]

    init(
        androidVersion: String,
        apiLevel: String,
        screen: AndroidDeviceScreen? = nil,
        languageIdentifier: String? = nil,
        displays: [AndroidDeviceDisplay] = []
    ) {
        self.androidVersion = androidVersion
        self.apiLevel = apiLevel
        self.screen = screen
        self.languageIdentifier = languageIdentifier
        self.displays = displays
    }

    var displayText: String {
        "Android \(androidVersion) / API \(apiLevel)"
    }

    var screenshotOverlayText: String {
        displayText
    }

    var languageDisplayText: String? {
        guard let languageIdentifier else {
            return nil
        }

        let languageName = Locale.current.localizedString(forIdentifier: languageIdentifier)
        return languageName.map { "\($0) (\(languageIdentifier))" } ?? languageIdentifier
    }
}

struct AndroidDeviceScreen: Equatable, Sendable {
    let physicalPixelSize: AndroidDisplaySize
    let dpSize: AndroidDisplaySize
    let usesDisplayOverride: Bool

    init?(
        physicalPixelSize: AndroidDisplaySize,
        logicalPixelSize: AndroidDisplaySize? = nil,
        logicalDensityDPI: Int,
        usesDisplayOverride: Bool = false
    ) {
        guard logicalDensityDPI > 0 else {
            return nil
        }

        let logicalPixelSize = logicalPixelSize ?? physicalPixelSize
        guard let dpSize = AndroidDisplaySize(
            width: Int((Double(logicalPixelSize.width) * 160 / Double(logicalDensityDPI)).rounded()),
            height: Int((Double(logicalPixelSize.height) * 160 / Double(logicalDensityDPI)).rounded())
        ) else {
            return nil
        }

        self.physicalPixelSize = physicalPixelSize
        self.dpSize = dpSize
        self.usesDisplayOverride = usesDisplayOverride
    }

    var displayText: String {
        let overrideDetail = usesDisplayOverride ? " (display override)" : ""
        return "\(physicalPixelSize.width) × \(physicalPixelSize.height) px · \(dpSize.width) × \(dpSize.height) dp\(overrideDetail)"
    }
}

/// One of several screens that are built into a device.
struct AndroidDeviceDisplay: Equatable, Sendable {
    let id: String
    let screen: AndroidDeviceScreen
}
