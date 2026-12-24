import Foundation

public struct AndroidDeviceDetails: Equatable, Sendable {
    public let androidVersion: String
    public let apiLevel: String
    public let screen: AndroidDeviceScreen?
    public let languageIdentifier: String?
    public let displays: [AndroidDeviceDisplay]

    public init(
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

    public var displayText: String {
        "Android \(androidVersion) / API \(apiLevel)"
    }

    public var screenshotOverlayText: String {
        displayText
    }

    public var languageDisplayText: String? {
        guard let languageIdentifier else {
            return nil
        }

        let languageName = Locale.current.localizedString(forIdentifier: languageIdentifier)
        return languageName.map { "\($0) (\(languageIdentifier))" } ?? languageIdentifier
    }
}

public struct AndroidDeviceScreen: Equatable, Sendable {
    public let physicalPixelSize: AndroidDisplaySize
    public let dpSize: AndroidDisplaySize
    public let usesDisplayOverride: Bool

    public init?(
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

    public var displayText: String {
        let overrideDetail = usesDisplayOverride ? " (display override)" : ""
        return "\(physicalPixelSize.width) × \(physicalPixelSize.height) px · \(dpSize.width) × \(dpSize.height) dp\(overrideDetail)"
    }
}

/// One of several screens that are built into a device.
public struct AndroidDeviceDisplay: Equatable, Sendable {
    public let id: String
    public let screen: AndroidDeviceScreen
}
