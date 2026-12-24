import Foundation
import MediaFraming
import XCTest

final class ImageJobTests: XCTestCase {
    private var fixture: ScreenshotFrameFixture!
    private let label = "Android 16 / API 36"

    override func setUpWithError() throws {
        fixture = try ScreenshotFrameFixture.make()
        try fixture.screenshotData.write(to: file("capture.png"))
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: fixture.temporaryDirectory)
    }

    func testMakesEveryImageWithTheLabelOnTopOfTheSkin() async throws {
        let kind = try await run(["frame": skin, "label": label, "halfSize": true])

        XCTAssertEqual(kind, "skin")
        let framed = await ScreenshotFrameRenderer(
            skinsURL: fixture.sdkRootURL.appendingPathComponent("skins"),
            avdURL: fixture.avdDirectoryURL
        ).framedPNG(from: fixture.screenshotData)
        let output = try XCTUnwrap(labeled(XCTUnwrap(framed).png))
        XCTAssertEqual(try image("output.png"), output)
        XCTAssertNotEqual(output, framed?.png)
        XCTAssertEqual(try image("labeled.png"), labeled(fixture.screenshotData))
        XCTAssertEqual(try image("half.png"), ScreenshotImageResizer.fiftyPercentPNG(from: output))
    }

    func testDrawsOnlyWhatWasAskedFor() async throws {
        let kind = try await run(["halfSize": false])
        XCTAssertNil(kind)
        XCTAssertEqual(try image("output.png"), fixture.screenshotData)
        XCTAssertThrowsError(try image("labeled.png"))
        XCTAssertThrowsError(try image("half.png"))

        let generic = try await run(["frame": [String: String](), "halfSize": false])
        XCTAssertEqual(generic, "generic")
        XCTAssertNotEqual(try image("output.png"), fixture.screenshotData)
    }

    func testNamesTheStepThatFailed() async throws {
        try Data("no image".utf8).write(to: file("capture.png"))
        let requests: [([String: Any], String)] = [
            (["frame": skin, "halfSize": false], "frame"),
            (["label": label, "halfSize": false], "label"),
            (["halfSize": true], "halfSize"),
            (["folder": "/nowhere", "halfSize": false], "helper"),
            (["version": 2, "halfSize": false], "helper"),
        ]
        for (request, step) in requests {
            do {
                _ = try await run(request)
                XCTFail("Expected \(step) to fail")
            } catch {
                XCTAssertEqual((error as? ImageJob.Failure)?.step, step)
            }
        }
    }

    private var skin: [String: String] {
        ["skins": fixture.sdkRootURL.path + "/skins", "avd": fixture.avdDirectoryURL.path]
    }

    private func run(_ request: [String: Any]) async throws -> String? {
        let whole = ["version": 1, "folder": fixture.temporaryDirectory.path].merging(request) { $1 }
        return try await ImageJob(json: JSONSerialization.data(withJSONObject: whole)).run()
    }

    private func labeled(_ image: Data) -> Data? {
        ScreenshotDeviceDetailsOverlayRenderer.overlay(text: label, on: image)
    }

    private func file(_ name: String) -> URL {
        fixture.temporaryDirectory.appendingPathComponent(name)
    }

    private func image(_ name: String) throws -> Data {
        try Data(contentsOf: file(name))
    }
}
