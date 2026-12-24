import AVFoundation
import XCTest
@testable import MediaFraming

final class VideoFramingTests: XCTestCase {
    func testBuildsGenericAndSDKVideoFrameGeometry() throws {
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

        let half = CGSize(width: 540, height: 1212)
        let place = try XCTUnwrap(ScreenRecordingFrameGeometry.sdk(layout: layout, videoSize: half)).geometry.videoRect
        XCTAssertEqual(place, place.integral, "a clip between two pixels is blurred")
        XCTAssertEqual(place.size, half)
    }

    // The job that `adbuddy` asks for

    func testAGenericFrameKeepsTheLengthOfAClip() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let clip = folder.appendingPathComponent("clip.mp4")
        try await TestVideo.write(to: clip)
        _ = try await run(clip, [:])

        let framed = AVURLAsset(url: folder.appendingPathComponent("framed.mp4"))
        let tracks = try await framed.loadTracks(withMediaType: .video)
        let size = try await XCTUnwrap(tracks.first).load(.naturalSize)
        let duration = try await framed.load(.duration)
        XCTAssertEqual(size, CGSize(width: 104, height: 168))
        XCTAssertEqual(CMTimeGetSeconds(duration), 1, accuracy: 0.01)
    }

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

    func testPutsTheClipWhereTheSkinHasItsScreen() async throws {
        for hasMask in [false, true] {
            let fixture = try ScreenshotFrameFixture.make(includesDisplayMask: hasMask)
            let folder = fixture.temporaryDirectory
            defer { try? FileManager.default.removeItem(at: folder) }
            // The screen is 32 pixels from the top and 48 from the bottom.
            let layout = fixture.sdkRootURL.appendingPathComponent("skins/pixel_test/layout")
            let text = try String(contentsOf: layout, encoding: .utf8)
            try text.replacingOccurrences(of: "height 12", with: "height 13").write(to: layout, atomically: true, encoding: .utf8)
            try ScreenshotFrameFixture.pngData(width: 8, height: 13, red: 0, green: 1, blue: 0)
                .write(to: layout.deletingLastPathComponent().appendingPathComponent("back.png"))
            let clip = folder.appendingPathComponent("clip.mp4")
            try await TestVideo.write(to: clip)
            let skin = ["skins": fixture.sdkRootURL.path + "/skins", "avd": fixture.avdDirectoryURL.path]
            let kind = try await run(clip, ["frame": skin])
            XCTAssertEqual(kind, "skin")

            let copy = try await firstPicture(of: folder.appendingPathComponent("framed.mp4"))
            XCTAssertEqual([copy.width, copy.height], [128, 208])
            XCTAssertGreaterThan(try color(in: copy, x: 56, y: 36)[0], 180, "the clip's own top")
            XCTAssertGreaterThan(try color(in: copy, x: 56, y: 156)[2], 180, "the clip's own bottom")
            // The last two are in a corner of the screen, which is round, and the skin's mask or
            // what is under it.
            for (x, y, isFrame) in [
                (56, 28, true), (56, 36, false), (56, 156, false), (56, 164, true),
                (28, 100, true), (36, 100, false), (34, 34, true), (72, 100, hasMask),
            ] {
                let color = try self.color(in: copy, x: x, y: y)
                XCTAssertEqual(color[1] > 200, isFrame, "\(hasMask) \(x) \(y) \(color)")
            }
        }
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
        func at(_ microseconds: Int64...) -> [CMTime] { microseconds.map { CMTime(value: $0, timescale: 1_000_000) } }
        let motion = (0..<40).map { CMTime(value: 240 + $0, timescale: 60) }
        // Android's recorder gives the last picture a tenth of a second, and the last one before
        // the screen turns as long as it takes.
        for (pictures, rest) in [
            ([.zero] + motion + at(10_000_000), 0.1), ([.zero] + motion, 0.1), ([.zero] + motion.dropLast(), 5),
            (at(0, 3_000_000, 10_000_000, 30_000_000), 0.1), (at(0, 2_000_000, 4_000_000, 4_016_700), 0.1),
            (at(0), 3), (at(0, 16_667), 0.005),
        ] {
            let last = try XCTUnwrap(pictures.last)
            let end = last + CMTime(seconds: rest, preferredTimescale: 1_000_000)
            try? FileManager.default.removeItem(at: clip)
            try await TestVideo.write(to: clip, pictures: pictures, end: end)

            _ = try await run(clip, [:])

            let copy = folder.appendingPathComponent("framed.mp4")
            let framed = try await self.pictures(of: copy)
            // The last one is shown as two.
            let expected = pictures.map(\.seconds) + [(last.seconds + end.seconds) / 2]
            XCTAssertEqual(framed.times.count, expected.count, "\(framed)")
            for (time, wanted) in zip(framed.times, expected) {
                XCTAssertEqual(time, wanted, accuracy: 0.002)
            }
            // Some players go by one of them, and some by the other.
            let length = try await AVURLAsset(url: copy).load(.duration)
            XCTAssertEqual(length.seconds, end.seconds, accuracy: 0.002)
            XCTAssertEqual(framed.end, end.seconds, accuracy: 0.002)
        }
    }

    func testTheCopyLooksLikeTheClip() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let turned = CGAffineTransform(a: 0, b: 1, c: -1, d: 0, tx: 128, ty: 0)
        let mirrored = CGAffineTransform(a: -1, b: 0, c: 0, d: 1, tx: 64, ty: 0)
        for (at, transform) in [CGAffineTransform.identity, turned, mirrored].enumerated() {
            let clip = folder.appendingPathComponent("\(at).mp4")
            try await TestVideo.write(to: clip, turned: transform)
            _ = try await run(clip, [:])
            let original = try await firstPicture(of: clip)
            let copy = try await firstPicture(of: folder.appendingPathComponent("framed.mp4"))
            let bezel = 20
            XCTAssertEqual(copy.width, original.width + bezel * 2)
            XCTAssertEqual(copy.height, original.height + bezel * 2)
            var seen: Set<[Int]> = []
            for (x, y) in [(1, 1), (3, 1), (1, 3), (3, 3)] {
                let (x, y) = (original.width * x / 4, original.height * y / 4)
                let wanted = try color(in: original, x: x, y: y)
                let color = try color(in: copy, x: x + bezel, y: y + bezel)
                for (one, other) in zip(color, wanted) { XCTAssertEqual(Double(one), Double(other), accuracy: 4) }
                seen.insert(wanted.map { $0 / 32 })
            }
            XCTAssertEqual(seen.count, 2, "The clip should have two colors.")
            // The frame itself, and what is around its corners.
            XCTAssertLessThan(try color(in: copy, x: copy.width / 2, y: bezel / 2).max() ?? 255, 20)
        }
    }

    private func firstPicture(of clip: URL) async throws -> CGImage {
        let generator = AVAssetImageGenerator(asset: AVURLAsset(url: clip))
        generator.appliesPreferredTrackTransform = true
        return try await generator.image(at: .zero).image
    }

    /// Counted from the top left.
    private func color(in image: CGImage, x: Int, y: Int) throws -> [Int] {
        let context = try XCTUnwrap(ImageCanvas.makeContext(width: 1, height: 1))
        context.draw(image, in: CGRect(x: -x, y: y - image.height + 1, width: image.width, height: image.height))
        let pixel = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
        return (0..<3).map { Int(pixel[$0]) }
    }

    /// When a player shows them. The times in the file can all be later by the same amount.
    private func pictures(of clip: URL) async throws -> (times: [Double], end: Double) {
        let asset = AVURLAsset(url: clip)
        let track = try await asset.loadTracks(withMediaType: .video)[0]
        let segment = try await track.load(.segments)[0]
        let start = segment.timeMapping.source.start.seconds
        let reader = try AVAssetReader(asset: asset)
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: nil)
        reader.add(output)
        reader.startReading()
        var times: [Double] = []
        var end = 0.0
        while let sample = output.copyNextSampleBuffer() {
            if CMSampleBufferGetNumSamples(sample) > 0 {
                let time = CMSampleBufferGetPresentationTimeStamp(sample)
                times.append(time.seconds - start)
                end = max(end, (time + CMSampleBufferGetDuration(sample)).seconds - start)
            }
        }
        return (times.sorted(), end)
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
