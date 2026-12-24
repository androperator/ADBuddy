import AVFoundation
import XCTest
@testable import MediaFraming

final class VideoFramingTests: XCTestCase {
    func testBuildsGenericAndSDKVideoFrameCompositionGeometry() throws {
        let genericGeometry = try XCTUnwrap(
            ScreenRecordingFrameGeometry.generic(for: CGSize(width: 100, height: 200))
        )
        XCTAssertEqual(genericGeometry.canvasSize, CGSize(width: 140, height: 240))
        XCTAssertEqual(genericGeometry.videoRect, CGRect(x: 20, y: 20, width: 100, height: 200))

        let oddGenericGeometry = try XCTUnwrap(
            ScreenRecordingFrameGeometry.generic(for: CGSize(width: 65, height: 129))
        )
        XCTAssertEqual(oddGenericGeometry.canvasSize, CGSize(width: 106, height: 170))

        let layout = AndroidSDKSkinFrameLayout(
            skinIdentifier: "pixel_test",
            canvasSize: CGSize(width: 1198, height: 2531),
            displayRect: CGRect(x: 55, y: 58, width: 1080, height: 2424),
            displayCornerRadius: 87,
            backdropImageURLs: [],
            displayMaskImageURLs: [],
            overlayImageURLs: [],
            frameOverlayImageURLs: []
        )
        let sdkFrame = try XCTUnwrap(ScreenRecordingFrameGeometry.sdk(
            layout: layout,
            videoSize: CGSize(width: 1080, height: 2424)
        ))
        XCTAssertEqual(sdkFrame.geometry.canvasSize, CGSize(width: 1198, height: 2532))
        XCTAssertEqual(sdkFrame.geometry.videoRect, CGRect(x: 55, y: 50, width: 1080, height: 2424))

        let configuration = try XCTUnwrap(ScreenRecordingVideoCompositionConfiguration(
            naturalVideoSize: CGSize(width: 1080, height: 2424),
            preferredTransform: .identity,
            frameGeometry: sdkFrame.geometry,
            nominalFrameRate: 30
        ))
        XCTAssertEqual(configuration.renderSize, CGSize(width: 1198, height: 2532))
        XCTAssertEqual(configuration.videoTransform, CGAffineTransform(translationX: 55, y: 50))
        XCTAssertEqual(configuration.frameDuration, CMTime(value: 1, timescale: 30))

        let rotatedGeometry = try XCTUnwrap(
            ScreenRecordingFrameGeometry.generic(for: CGSize(width: 1080, height: 1920))
        )
        let rotatedConfiguration = try XCTUnwrap(ScreenRecordingVideoCompositionConfiguration(
            naturalVideoSize: CGSize(width: 1920, height: 1080),
            preferredTransform: CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: 1080, ty: 0),
            frameGeometry: rotatedGeometry,
            nominalFrameRate: 30
        ))
        XCTAssertEqual(
            CGRect(x: 0, y: 0, width: 1920, height: 1080)
                .applying(rotatedConfiguration.videoTransform)
                .standardized,
            rotatedGeometry.videoRect
        )
    }
}
