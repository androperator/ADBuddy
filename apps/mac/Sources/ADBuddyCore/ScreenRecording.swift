import Foundation

public struct ScreenRecordingOptions: Equatable, Sendable {
    public static let `default` = ScreenRecordingOptions(
        bitRateMegabitsPerSecond: 8,
        resolution: .native,
        showsTaps: false
    )

    public let bitRateMegabitsPerSecond: Int
    public let resolution: ScreenRecordingResolution
    public let showsTaps: Bool

    public init(
        bitRateMegabitsPerSecond: Int,
        resolution: ScreenRecordingResolution,
        showsTaps: Bool
    ) {
        self.bitRateMegabitsPerSecond = bitRateMegabitsPerSecond
        self.resolution = resolution
        self.showsTaps = showsTaps
    }

    public var validationMessage: String? {
        guard (1...200).contains(bitRateMegabitsPerSecond) else {
            return "Use a bit rate between 1 and 200 Mbps."
        }
        return nil
    }
}

public struct ScreenRecordingFramingOptions: Equatable, Sendable {
    public static let disabled = ScreenRecordingFramingOptions(addsFrame: false)

    public let addsFrame: Bool
    /// Only on the framed copy.
    public let overlaysDeviceDetails: Bool

    public init(addsFrame: Bool, overlaysDeviceDetails: Bool = false) {
        self.addsFrame = addsFrame
        self.overlaysDeviceDetails = overlaysDeviceDetails
    }
}

public struct ScreenRecordingClip: Equatable, Sendable {
    public let primaryFileURL: URL
    public let originalFileURL: URL?

    public init(primaryFileURL: URL, originalFileURL: URL?) {
        self.primaryFileURL = primaryFileURL
        self.originalFileURL = originalFileURL
    }

    public var savedFileURLs: [URL] {
        if let originalFileURL {
            [originalFileURL, primaryFileURL]
        } else {
            [primaryFileURL]
        }
    }
}

public struct ScreenRecordingCaptureOutput: Equatable, Sendable {
    /// In the order they were recorded. There is always one.
    public let clips: [ScreenRecordingClip]
    /// What went wrong although there is a recording.
    public let warning: String?

    public init(clips: [ScreenRecordingClip], warning: String? = nil) {
        precondition(!clips.isEmpty)
        self.clips = clips
        self.warning = warning
    }

    public var primaryFileURLs: [URL] { clips.map(\.primaryFileURL) }
    public var savedFileURLs: [URL] { clips.flatMap(\.savedFileURLs) }
}

public enum ScreenRecordingResolution: Int, CaseIterable, Equatable, Identifiable, Sendable {
    case native = 100
    case seventyFivePercent = 75
    case fiftyPercent = 50
    case twentyFivePercent = 25

    public var id: Int {
        rawValue
    }

    public var displayName: String {
        "\(rawValue)"
    }
}

public enum ScreenRecordingActivity: Equatable {
    case preparing(AndroidDevice)
    case recording(AndroidDevice)
    /// The clips are being saved, or framed.
    case stopping(AndroidDevice)
}

public enum ScreenRecordingFeedback: Equatable {
    case success(URL, warning: String?, copiedToClipboard: Bool, clipCount: Int = 1)
    case failure(String)

    public var isSuccess: Bool {
        if case .success = self {
            return true
        }
        return false
    }

    /// Whether it says something that the user has to know, such as that taps are still shown.
    public var needsAttention: Bool {
        if case .success(_, warning: nil, _, _) = self {
            return false
        }
        return true
    }

    public var title: String {
        switch self {
        case .success(_, let warning, _, let clipCount):
            if clipCount > 1 {
                warning == nil ? "Recording Clips Saved" : "Recording Clips Saved with Warning"
            } else {
                warning == nil ? "Recording Saved" : "Recording Saved with Warning"
            }
        case .failure:
            "Recording Failed"
        }
    }

    public var detail: String {
        switch self {
        case .success(let fileURL, let warning, let copiedToClipboard, let clipCount):
            if clipCount > 1 {
                let summary = "Saved \(clipCount) recording clips." + (copiedToClipboard ? " Copied to the clipboard." : "")
                return warning.map { summary + " " + $0 } ?? summary
            }
            let copyDetail = copiedToClipboard
                ? "\(fileURL.lastPathComponent) copied to the clipboard."
                : fileURL.lastPathComponent
            guard let warning else {
                return copyDetail
            }
            return copiedToClipboard ? "\(warning) Copied to the clipboard." : warning
        case .failure(let message):
            return message
        }
    }
}
