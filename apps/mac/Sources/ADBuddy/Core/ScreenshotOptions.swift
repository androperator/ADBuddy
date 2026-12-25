import Foundation

struct ScreenshotFramingOptions: Equatable, Sendable {
    static let disabled = ScreenshotFramingOptions(
        addsFrame: false,
        alsoSavesOriginal: false,
        overlaysDeviceDetails: false
    )

    let addsFrame: Bool
    let alsoSavesOriginal: Bool
    let overlaysDeviceDetails: Bool

    init(
        addsFrame: Bool,
        alsoSavesOriginal: Bool,
        overlaysDeviceDetails: Bool = false
    ) {
        self.addsFrame = addsFrame
        self.alsoSavesOriginal = addsFrame && alsoSavesOriginal
        self.overlaysDeviceDetails = overlaysDeviceDetails
    }
}

struct ScreenshotOutputOptions: Equatable, Sendable {
    static let standard = ScreenshotOutputOptions(alsoSavesFiftyPercentCopy: false)

    let alsoSavesFiftyPercentCopy: Bool

    init(alsoSavesFiftyPercentCopy: Bool) {
        self.alsoSavesFiftyPercentCopy = alsoSavesFiftyPercentCopy
    }
}

struct ScreenshotCaptureOutput: Equatable, Sendable {
    let primaryFileURL: URL
    let originalFileURL: URL?
    let fiftyPercentFileURL: URL?

    init(
        primaryFileURL: URL,
        originalFileURL: URL?,
        fiftyPercentFileURL: URL? = nil
    ) {
        self.primaryFileURL = primaryFileURL
        self.originalFileURL = originalFileURL
        self.fiftyPercentFileURL = fiftyPercentFileURL
    }

    var savedFileURLs: [URL] {
        [originalFileURL, primaryFileURL, fiftyPercentFileURL].compactMap { $0 }
    }
}
