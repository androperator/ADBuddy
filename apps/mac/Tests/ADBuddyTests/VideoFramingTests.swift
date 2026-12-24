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

    // The job that `adbuddy` asks for

    func testDrawsTheSkinAndTheLabelOnAClip() async throws {
        let fixture = try ScreenshotFrameFixture.make()
        let folder = fixture.temporaryDirectory
        defer { try? FileManager.default.removeItem(at: folder) }
        let clip = folder.appendingPathComponent("a clip.mp4")
        try await TestVideo.write(to: clip)
        let skin = ["skins": fixture.sdkRootURL.path + "/skins", "avd": fixture.avdDirectoryURL.path]

        let (kind, plain) = try await frames(of: clip, ["frame": skin])
        XCTAssertEqual(kind, "skin")
        let (_, labeled) = try await frames(of: clip, ["frame": skin, "label": "Android 16 / API 36"])
        XCTAssertNotEqual(plain, labeled)
        let (generic, other) = try await frames(of: clip, ["frame": [String: String]()])
        XCTAssertEqual(generic, "generic")
        XCTAssertNotEqual(plain, other)
    }

    func testSaysWhyAClipCannotBeFramed() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let clip = folder.appendingPathComponent("clip.mp4")
        try Data("no video".utf8).write(to: clip)
        for (extra, step) in [([:], "frame"), (["version": 2], "helper"), (["frame": 1], "helper")] as [([String: Any], String)] {
            do {
                _ = try await run(clip, extra)
                XCTFail("Expected \(step) to fail")
            } catch {
                XCTAssertEqual((error as? Job.Failure)?.step, step)
            }
        }
    }

    /// Android sends a picture only when the screen changes.
    func testPicturesAreShownWhenTheClipShowsThem() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let clip = folder.appendingPathComponent("clip.mp4")
        let motion = (0..<30).map { CMTime(value: 240 + $0, timescale: 60) }
        let still = [0, 3, 10, 30].map { CMTime(value: $0, timescale: 1) }
        for pictures in [[.zero] + motion + [CMTime(value: 10, timescale: 1)], still] {
            // Android's recorder gives the last picture this long.
            let end = try XCTUnwrap(pictures.last) + CMTime(value: 1, timescale: 10)
            try? FileManager.default.removeItem(at: clip)
            try await TestVideo.write(to: clip, pictures: pictures, end: end)

            _ = try await run(clip, [:])

            let copy = folder.appendingPathComponent("framed.mp4")
            let framed = try await pictureTimes(of: copy)
            let expected = try await pictureTimes(of: clip)
            XCTAssertEqual(expected.count, pictures.count)
            XCTAssertEqual(framed.count, expected.count, "\(framed)")
            for (time, wanted) in zip(framed, expected) {
                XCTAssertEqual(time, wanted, accuracy: 0.002)
            }
            let length = try await AVURLAsset(url: copy).load(.duration)
            XCTAssertEqual(length.seconds, end.seconds, accuracy: 0.002)
        }
    }

    /// When a player shows them. The times in the file can all be later by the same amount.
    private func pictureTimes(of clip: URL) async throws -> [Double] {
        let asset = AVURLAsset(url: clip)
        let track = try await asset.loadTracks(withMediaType: .video)[0]
        let segment = try await track.load(.segments)[0]
        let start = segment.timeMapping.source.start.seconds
        let reader = try AVAssetReader(asset: asset)
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: nil)
        reader.add(output)
        reader.startReading()
        var times: [Double] = []
        while let sample = output.copyNextSampleBuffer() {
            if CMSampleBufferGetNumSamples(sample) > 0 {
                times.append(CMSampleBufferGetPresentationTimeStamp(sample).seconds - start)
            }
        }
        return times.sorted()
    }

    private func run(_ clip: URL, _ wishes: [String: Any]) async throws -> String {
        let output = clip.deletingLastPathComponent().appendingPathComponent("framed.mp4")
        try? FileManager.default.removeItem(at: output)
        let request: [String: Any] = [
            "version": 1, "input": clip.path, "output": output.path, "frame": [String: String](),
        ]
        let whole = request.merging(wishes) { $1 }
        return try await VideoJob(json: JSONSerialization.data(withJSONObject: whole)).run()
    }

    /// The kind of frame, and what the first picture looks like.
    private func frames(of clip: URL, _ wishes: [String: Any]) async throws -> (String, Data) {
        let kind = try await run(clip, wishes)
        let asset = AVURLAsset(url: clip.deletingLastPathComponent().appendingPathComponent("framed.mp4"))
        let picture = try await AVAssetImageGenerator(asset: asset).image(at: .zero).image
        return (kind, try XCTUnwrap(picture.dataProvider?.data) as Data)
    }
}
