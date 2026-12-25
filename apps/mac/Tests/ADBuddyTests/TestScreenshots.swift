import Foundation
@testable import ADBuddyCore

/// Gives these answers in turn, and keeps what it was asked for.
actor TestScreenshots: ScreenshotTaking {
    struct Request: Equatable {
        let device: AndroidDevice
        let sdkPath: String
        let folder: URL
        let framing: ScreenshotFramingOptions
        let output: ScreenshotOutputOptions
    }

    private var results: [ScreenshotResult]
    private(set) var requests: [Request] = []

    init(_ results: [ScreenshotResult]) {
        self.results = results
    }

    func screenshot(
        ofDevice device: AndroidDevice,
        sdk: AndroidSDK,
        in folder: URL,
        framing: ScreenshotFramingOptions,
        output: ScreenshotOutputOptions
    ) async -> ScreenshotResult {
        requests.append(
            .init(device: device, sdkPath: sdk.rootPath, folder: folder, framing: framing, output: output)
        )
        return results.removeFirst()
    }
}
