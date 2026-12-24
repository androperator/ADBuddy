import Foundation
import MediaFraming

public enum ScreenshotCaptureResult: Equatable, Sendable {
    case success(ScreenshotCaptureOutput)
    case failure(ScreenshotCaptureError)
}

public enum ScreenshotCaptureError: Equatable, Sendable {
    case deviceUnavailable
    case droidSimUnavailable
    case droidSimFailed(String)
    case adbFailed(String)
    case invalidPNG
    case unableToAddDeviceDetails
    case unableToAddFrame
    case unableToCreateFiftyPercentCopy
    case unableToSave(String)

    public var message: String {
        switch self {
        case .deviceUnavailable:
            "The selected device is not connected and authorized."
        case .droidSimUnavailable:
            "ADBuddy cannot take a screenshot of this DroidSim app."
        case .adbFailed(let message), .droidSimFailed(let message):
            message
        case .invalidPNG:
            "ADB did not return valid PNG screenshot data."
        case .unableToAddDeviceDetails:
            "Could not add the Android version and API level to the screenshot."
        case .unableToAddFrame:
            "Could not add a frame to the screenshot."
        case .unableToCreateFiftyPercentCopy:
            "Could not create a 50% size copy of the screenshot."
        case .unableToSave(let message):
            "Could not save the screenshot: \(message)"
        }
    }
}

public protocol ScreenshotFileManaging: Sendable {
    func ensureDirectoryExists(at directoryURL: URL) throws
    func fileExists(at fileURL: URL) -> Bool
    func write(_ data: Data, to fileURL: URL) throws
}

public struct LocalScreenshotFileManager: ScreenshotFileManaging {
    public init() {}

    public func ensureDirectoryExists(at directoryURL: URL) throws {
        try FileManager.default.createDirectory(
            at: directoryURL,
            withIntermediateDirectories: true
        )
    }

    public func fileExists(at fileURL: URL) -> Bool {
        FileManager.default.fileExists(atPath: fileURL.path)
    }

    public func write(_ data: Data, to fileURL: URL) throws {
        try data.write(to: fileURL, options: .withoutOverwriting)
    }
}

public struct ScreenshotService: Sendable {
    private let adbPath: String
    private let sdkRootPath: String?
    private let processRunner: any ProcessRunning
    private let fileManager: any ScreenshotFileManaging
    private let droidSim: DroidSimService?

    public init(
        adbPath: String,
        sdkRootPath: String? = nil,
        processRunner: any ProcessRunning,
        fileManager: any ScreenshotFileManaging = LocalScreenshotFileManager(),
        droidSim: DroidSimService? = nil
    ) {
        self.adbPath = adbPath
        self.sdkRootPath = sdkRootPath
        self.processRunner = processRunner
        self.fileManager = fileManager
        self.droidSim = droidSim
    }

    public func capture(
        device: AndroidDevice,
        destination: URL,
        framing: ScreenshotFramingOptions = .disabled,
        output: ScreenshotOutputOptions = .standard,
        date: Date = Date()
    ) async -> ScreenshotCaptureResult {
        guard device.isUsable else {
            return .failure(.deviceUnavailable)
        }

        let processResult: ProcessResult
        if device.kind == .droidSim {
            // DroidSim's ADB endpoint does not implement screencap.
            guard let droidSim, let instance = device.droidSimInstance else {
                return .failure(.droidSimUnavailable)
            }
            processResult = await droidSim.captureScreenshot(of: instance)
            guard processResult.succeeded else {
                return .failure(.droidSimFailed(DroidSimService.failureMessage(from: processResult)))
            }
        } else {
            processResult = await processRunner.run(
                executablePath: adbPath,
                arguments: ["-s", device.serial, "exec-out", "screencap", "-p"]
            )
        }

        guard processResult.succeeded else {
            return .failure(.adbFailed(adbFailureMessage(from: processResult)))
        }

        guard let screenshotData = pngData(from: processResult.standardOutput) else {
            return .failure(.invalidPNG)
        }

        let deviceDetails: AndroidDeviceDetails?
        if framing.overlaysDeviceDetails {
            guard let resolvedDeviceDetails = await AndroidDeviceDetailsService(
                adbPath: adbPath,
                processRunner: processRunner
            ).details(for: device) else {
                return .failure(.unableToAddDeviceDetails)
            }
            deviceDetails = resolvedDeviceDetails
        } else {
            deviceDetails = nil
        }

        let annotatedScreenshotData: Data
        if let deviceDetails {
            guard let overlayData = ScreenshotDeviceDetailsOverlayRenderer.overlay(
                text: deviceDetails.screenshotOverlayText,
                on: screenshotData
            ) else {
                return .failure(.unableToAddDeviceDetails)
            }
            annotatedScreenshotData = overlayData
        } else {
            annotatedScreenshotData = screenshotData
        }

        let framingData: Data?
        if framing.addsFrame {
            guard let unannotatedFrameData = await ScreenshotFrameRenderer(
                skinsURL: sdkRootPath.map {
                    URL(fileURLWithPath: $0).appendingPathComponent("skins", isDirectory: true)
                },
                avdURL: device.avd.map { URL(fileURLWithPath: $0.path, isDirectory: true) }
            ).framedPNG(from: screenshotData) else {
                return .failure(.unableToAddFrame)
            }

            if let deviceDetails {
                guard let frameWithOverlayData = ScreenshotDeviceDetailsOverlayRenderer.overlay(
                    text: deviceDetails.screenshotOverlayText,
                    on: unannotatedFrameData.png
                ) else {
                    return .failure(.unableToAddDeviceDetails)
                }
                framingData = frameWithOverlayData
            } else {
                framingData = unannotatedFrameData.png
            }
        } else {
            framingData = nil
        }

        let primaryScreenshotData = framingData ?? annotatedScreenshotData
        let fiftyPercentScreenshotData: Data?
        if output.alsoSavesFiftyPercentCopy {
            guard let resizedScreenshotData = ScreenshotImageResizer.fiftyPercentPNG(
                from: primaryScreenshotData
            ) else {
                return .failure(.unableToCreateFiftyPercentCopy)
            }
            fiftyPercentScreenshotData = resizedScreenshotData
        } else {
            fiftyPercentScreenshotData = nil
        }

        let isFramed = framingData != nil
        let fileURLs = ScreenshotFilename.uniqueScreenshotURLs(
            in: destination,
            deviceName: device.displayName,
            date: date,
            primarySuffix: isFramed ? "_framed" : "",
            alsoSavesOriginal: isFramed && framing.alsoSavesOriginal,
            alsoSavesFiftyPercentCopy: output.alsoSavesFiftyPercentCopy,
            fileExists: fileManager.fileExists(at:)
        )

        do {
            try fileManager.ensureDirectoryExists(at: destination)
            if let originalFileURL = fileURLs.originalFileURL {
                try fileManager.write(annotatedScreenshotData, to: originalFileURL)
            }
            try fileManager.write(primaryScreenshotData, to: fileURLs.primaryFileURL)
            if let fiftyPercentFileURL = fileURLs.fiftyPercentFileURL,
               let fiftyPercentScreenshotData {
                try fileManager.write(fiftyPercentScreenshotData, to: fiftyPercentFileURL)
            }
            return .success(ScreenshotCaptureOutput(
                primaryFileURL: fileURLs.primaryFileURL,
                originalFileURL: fileURLs.originalFileURL,
                fiftyPercentFileURL: fileURLs.fiftyPercentFileURL
            ))
        } catch {
            return .failure(.unableToSave(error.localizedDescription))
        }
    }

    private func pngData(from output: Data) -> Data? {
        let signature = Data([137, 80, 78, 71, 13, 10, 26, 10])
        let IHDR: [UInt8] = [73, 72, 68, 82]

        // ADB exec-out can merge screencap's diagnostic text with its binary output.
        guard let signatureRange = output.range(of: signature),
              String(data: output[..<signatureRange.lowerBound], encoding: .utf8) != nil else {
            return nil
        }
        let data = Data(output[signatureRange.lowerBound...])
        guard data.count >= 24, Array(data[12..<16]) == IHDR else {
            return nil
        }
        if signatureRange.lowerBound > output.startIndex {
            AppLogger.screenshot.info("Removed leading screencap diagnostics before PNG data")
        }
        return data
    }

    private func adbFailureMessage(from result: ProcessResult) -> String {
        if result.wasCancelled {
            return "Screenshot capture was cancelled."
        }

        if let failureDescription = result.failureDescription, !failureDescription.isEmpty {
            return "Could not start ADB: \(failureDescription)"
        }

        let standardError = String(decoding: result.standardError, as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        if !standardError.isEmpty {
            return standardError
        }

        if let exitStatus = result.exitStatus {
            return "ADB exited with status \(exitStatus)."
        }

        return "ADB did not return a result."
    }
}
