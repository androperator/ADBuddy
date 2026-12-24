import Foundation
import MediaFraming

public struct ScreenRecordingFramingOptions: Equatable, Sendable {
    public static let disabled = ScreenRecordingFramingOptions(
        addsFrame: false,
        overlaysDeviceDetails: false
    )

    public let addsFrame: Bool
    public let overlaysDeviceDetails: Bool

    public init(addsFrame: Bool, overlaysDeviceDetails: Bool = false) {
        self.addsFrame = addsFrame
        self.overlaysDeviceDetails = overlaysDeviceDetails
    }
}

public enum ScreenRecordingFramingResult: Equatable, Sendable {
    case success
    case failure(String)
    case cancelled
}

public protocol ScreenRecordingFraming: Sendable {
    func frame(
        recordingAt inputURL: URL,
        outputURL: URL,
        device: AndroidDevice,
        overlaysDeviceDetails: Bool
    ) async -> ScreenRecordingFramingResult
}

public struct AVFoundationScreenRecordingFramer: ScreenRecordingFraming, Sendable {
    private let adbPath: String
    private let sdkRootURL: URL?
    private let processRunner: any ProcessRunning

    public init(
        adbPath: String,
        sdkRootPath: String?,
        processRunner: any ProcessRunning
    ) {
        self.adbPath = adbPath
        sdkRootURL = sdkRootPath.map(URL.init(fileURLWithPath:))
        self.processRunner = processRunner
    }

    public func frame(
        recordingAt inputURL: URL,
        outputURL: URL,
        device: AndroidDevice,
        overlaysDeviceDetails: Bool
    ) async -> ScreenRecordingFramingResult {
        guard !Task.isCancelled else {
            return .cancelled
        }
        guard !FileManager.default.fileExists(atPath: outputURL.path) else {
            return .failure("A framed recording already exists at \(outputURL.lastPathComponent).")
        }

        var label: String?
        if overlaysDeviceDetails {
            guard let details = await AndroidDeviceDetailsService(
                adbPath: adbPath,
                processRunner: processRunner
            ).details(for: device) else {
                return .failure("Could not read the Android version and API level for the overlay.")
            }
            label = details.screenshotOverlayText
        }

        // Only an emulator has a skin that belongs to it.
        let avd = device.kind == .emulator ? device.avd : nil
        let framer = VideoFramer(
            skinsURL: sdkRootURL?.appendingPathComponent("skins", isDirectory: true),
            avdURL: avd.map { URL(fileURLWithPath: $0.path, isDirectory: true) }
        )
        let temporaryURL = outputURL.deletingLastPathComponent().appendingPathComponent(
            ".adbuddy-framed-\(UUID().uuidString).partial.mp4"
        )
        defer {
            try? FileManager.default.removeItem(at: temporaryURL)
        }
        switch await framer.frame(clip: inputURL, to: temporaryURL, label: label) {
        case .success:
            do {
                try FileManager.default.moveItem(at: temporaryURL, to: outputURL)
                return .success
            } catch {
                return .failure("Could not save the framed recording: \(error.localizedDescription)")
            }
        case .failure(let message):
            return .failure(message)
        case .cancelled:
            return .cancelled
        }
    }
}
