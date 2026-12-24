import Foundation

public struct ScreenshotFramingOptions: Equatable, Sendable {
    public static let disabled = ScreenshotFramingOptions(
        addsFrame: false,
        alsoSavesOriginal: false,
        overlaysDeviceDetails: false
    )

    public let addsFrame: Bool
    public let alsoSavesOriginal: Bool
    public let overlaysDeviceDetails: Bool

    public init(
        addsFrame: Bool,
        alsoSavesOriginal: Bool,
        overlaysDeviceDetails: Bool = false
    ) {
        self.addsFrame = addsFrame
        self.alsoSavesOriginal = addsFrame && alsoSavesOriginal
        self.overlaysDeviceDetails = overlaysDeviceDetails
    }
}

public struct ScreenshotOutputOptions: Equatable, Sendable {
    public static let standard = ScreenshotOutputOptions(alsoSavesFiftyPercentCopy: false)

    public let alsoSavesFiftyPercentCopy: Bool

    public init(alsoSavesFiftyPercentCopy: Bool) {
        self.alsoSavesFiftyPercentCopy = alsoSavesFiftyPercentCopy
    }
}

public struct ScreenshotCaptureOutput: Equatable, Sendable {
    public let primaryFileURL: URL
    public let originalFileURL: URL?
    public let fiftyPercentFileURL: URL?

    public init(
        primaryFileURL: URL,
        originalFileURL: URL?,
        fiftyPercentFileURL: URL? = nil
    ) {
        self.primaryFileURL = primaryFileURL
        self.originalFileURL = originalFileURL
        self.fiftyPercentFileURL = fiftyPercentFileURL
    }

    public var savedFileURLs: [URL] {
        [originalFileURL, primaryFileURL, fiftyPercentFileURL].compactMap { $0 }
    }
}
