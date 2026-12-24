import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers
import XCTest
import MediaFraming

/// What the frames and labels look like. `ImageJobTests` has which images are made.
final class ImageFramingTests: XCTestCase {
    func testClipsTheScreenshotToTheSDKSkinsRoundedDisplayCorners() async throws {
        let framed = try await framedPixels(ScreenshotFrameFixture.make())

        let bezelPixel = framed.pixel(atX: 100, y: 100)
        XCTAssertEqual(framed.pixel(atX: 200, y: 200), bezelPixel)
        XCTAssertEqual(framed.pixel(atX: 599, y: 200), bezelPixel)
        XCTAssertEqual(framed.pixel(atX: 200, y: 999), bezelPixel)
        XCTAssertNotEqual(framed.pixel(atX: 400, y: 200), bezelPixel)
    }

    func testUsesTheSDKSkinsMaskToExcludeTheScreenshotFromTheFrameEdge() async throws {
        let framed = try await framedPixels(ScreenshotFrameFixture.make(includesDisplayMask: true))

        let maskedFramePixel = framed.pixel(atX: 450, y: 600)
        XCTAssertLessThan(maskedFramePixel[0], 10)
        XCTAssertGreaterThan(maskedFramePixel[1], 200)
    }

    func testVideoDisplayMaskPreservesSkinEdgesWithoutCameraCutouts() throws {
        let fixture = try ScreenshotFrameFixture.make(
            includesDisplayMask: true,
            includesInteriorMaskCutout: true
        )
        defer {
            try? FileManager.default.removeItem(at: fixture.temporaryDirectory)
        }

        let maskURL = fixture.sdkRootURL
            .appendingPathComponent("skins/pixel_test/mask.png")
        let layout = AndroidSDKSkinFrameLayout(
            skinIdentifier: "pixel_test",
            canvasSize: CGSize(width: 4, height: 8),
            displayRect: CGRect(x: 0, y: 0, width: 4, height: 8),
            displayCornerRadius: 0,
            backdropImageURLs: [],
            displayMaskImageURLs: [PositionedSkinAsset(url: maskURL, origin: .zero)],
            overlayImageURLs: [],
            frameOverlayImageURLs: []
        )

        let displayMask = try XCTUnwrap(
            AndroidSDKSkinFrameRenderer.displayMaskImage(using: layout, scale: 1)
        )
        let pixels = try XCTUnwrap(pixelImage(in: displayMask))

        // The edge-connected mask component still excludes video.
        XCTAssertEqual(pixels.pixel(atX: 2, y: 0)[3], 0)
        // The isolated camera-cutout component is intentionally left drawable.
        XCTAssertEqual(pixels.pixel(atX: 1, y: 4)[3], 255)
    }

    func testUsesAGenericFrameWithoutASkin() async throws {
        let screenshotData = try ScreenshotFrameFixture.verticallySplitPNGData(width: 100, height: 200)

        let result = await ScreenshotFrameRenderer(skinsURL: nil, avdURL: nil).framedPNG(from: screenshotData)
        let framed = try XCTUnwrap(result)

        XCTAssertFalse(framed.usesSkin)
        XCTAssertEqual(try XCTUnwrap(imageSize(in: framed.png)), CGSize(width: 140, height: 240))
        let originalPixels = try XCTUnwrap(pixelImage(in: screenshotData))
        let framedPixels = try XCTUnwrap(pixelImage(in: framed.png))
        XCTAssertNotEqual(originalPixels.pixel(atX: 50, y: 40), originalPixels.pixel(atX: 50, y: 160))
        XCTAssertEqual(framedPixels.pixel(atX: 70, y: 60), originalPixels.pixel(atX: 50, y: 40))
        XCTAssertEqual(framedPixels.pixel(atX: 70, y: 180), originalPixels.pixel(atX: 50, y: 160))

        let half = try XCTUnwrap(ScreenshotImageResizer.fiftyPercentPNG(from: framed.png))
        XCTAssertEqual(try XCTUnwrap(imageSize(in: half)), CGSize(width: 70, height: 120))
    }

    func testWritesTheLabelInTheTopLeftCorner() throws {
        let screenshotData = try ScreenshotFrameFixture.pngData(width: 400, height: 800, red: 0, green: 0, blue: 1)

        let labeled = try XCTUnwrap(
            ScreenshotDeviceDetailsOverlayRenderer.overlay(text: "Android 16 / API 36", on: screenshotData)
        )

        XCTAssertEqual(try XCTUnwrap(imageSize(in: labeled)), CGSize(width: 400, height: 800))
        let originalPixels = try XCTUnwrap(pixelImage(in: screenshotData))
        let labeledPixels = try XCTUnwrap(pixelImage(in: labeled))
        XCTAssertTrue(labeledPixels.differs(
            from: originalPixels,
            in: CGRect(x: 0, y: 0, width: 200, height: 160)
        ))
        XCTAssertFalse(labeledPixels.differs(
            from: originalPixels,
            in: CGRect(x: 0, y: 640, width: 200, height: 160)
        ))
    }

    /// A red screenshot, 100 times as large as the skin's display, in the skin.
    private func framedPixels(_ fixture: ScreenshotFrameFixture) async throws -> PixelImage {
        defer {
            try? FileManager.default.removeItem(at: fixture.temporaryDirectory)
        }
        let result = try await ScreenshotFrameRenderer(
            skinsURL: fixture.sdkRootURL.appendingPathComponent("skins"),
            avdURL: fixture.avdDirectoryURL
        ).framedPNG(from: ScreenshotFrameFixture.pngData(width: 400, height: 800, red: 1, green: 0, blue: 0))
        let framed = try XCTUnwrap(result)
        XCTAssertTrue(framed.usesSkin)
        XCTAssertEqual(try XCTUnwrap(imageSize(in: framed.png)), CGSize(width: 800, height: 1_200))
        return try XCTUnwrap(pixelImage(in: framed.png))
    }

    private func imageSize(in data: Data) -> CGSize? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
            return nil
        }
        return CGSize(width: image.width, height: image.height)
    }

    private func pixelImage(in data: Data) -> PixelImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let image = CGImageSourceCreateImageAtIndex(source, 0, nil) else {
            return nil
        }

        return pixelImage(in: image)
    }

    private func pixelImage(in image: CGImage) -> PixelImage? {
        var pixels = [UInt8](repeating: 0, count: image.width * image.height * 4)
        let didDraw = pixels.withUnsafeMutableBytes { bytes in
            guard let context = CGContext(
                data: bytes.baseAddress,
                width: image.width,
                height: image.height,
                bitsPerComponent: 8,
                bytesPerRow: image.width * 4,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGBitmapInfo.byteOrder32Big.rawValue
                    | CGImageAlphaInfo.premultipliedLast.rawValue
            ) else {
                return false
            }
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            return true
        }
        return didDraw ? PixelImage(width: image.width, height: image.height, pixels: pixels) : nil
    }
}

private struct PixelImage {
    let width: Int
    let height: Int
    let pixels: [UInt8]

    func pixel(atX x: Int, y: Int) -> [UInt8] {
        let index = (y * width + x) * 4
        return Array(pixels[index..<(index + 4)])
    }

    func differs(from other: PixelImage, in rect: CGRect) -> Bool {
        guard width == other.width,
              height == other.height,
              rect.minX >= 0,
              rect.minY >= 0,
              rect.maxX <= CGFloat(width),
              rect.maxY <= CGFloat(height) else {
            return false
        }

        for y in Int(rect.minY)..<Int(rect.maxY) {
            for x in Int(rect.minX)..<Int(rect.maxX) {
                if pixel(atX: x, y: y) != other.pixel(atX: x, y: y) {
                    return true
                }
            }
        }
        return false
    }
}

struct ScreenshotFrameFixture {
    let temporaryDirectory: URL
    let sdkRootURL: URL
    let avdDirectoryURL: URL
    let screenshotData: Data

    static func make(
        includesDisplayMask: Bool = false,
        includesInteriorMaskCutout: Bool = false
    ) throws -> ScreenshotFrameFixture {
        let temporaryDirectory = FileManager.default.temporaryDirectory
            .appendingPathComponent("ADBuddyScreenshotFrameTests-\(UUID().uuidString)", isDirectory: true)
        let sdkRootURL = temporaryDirectory.appendingPathComponent("sdk", isDirectory: true)
        let skinDirectoryURL = sdkRootURL
            .appendingPathComponent("skins", isDirectory: true)
            .appendingPathComponent("pixel_test", isDirectory: true)
        let avdDirectoryURL = temporaryDirectory.appendingPathComponent("Pixel_Test.avd", isDirectory: true)

        try FileManager.default.createDirectory(at: skinDirectoryURL, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: avdDirectoryURL, withIntermediateDirectories: true)

        let foreground = includesDisplayMask
            ? """
              foreground {
                mask mask.png
              }
            """
            : ""
        try Data(
            """
            parts {
              device {
                display {
                  width 4
                  height 8
                  x 0
                  y 0
                  corner_radius 1
                }
              }
              portrait {
                background {
                  image back.png
                }
            \(foreground)
              }
            }
            layouts {
              portrait {
                width 8
                height 12
                part1 {
                  name portrait
                  x 0
                  y 0
                }
                part2 {
                  name device
                  x 2
                  y 2
                }
              }
            }
            """.utf8
        ).write(to: skinDirectoryURL.appendingPathComponent("layout"))
        try Data("skin.name=pixel_test\n".utf8).write(
            to: avdDirectoryURL.appendingPathComponent("config.ini")
        )
        try pngData(width: 8, height: 12, red: 0, green: 1, blue: 0).write(
            to: skinDirectoryURL.appendingPathComponent("back.png")
        )
        if includesDisplayMask {
            try displayMaskPNGData(includesInteriorCutout: includesInteriorMaskCutout).write(
                to: skinDirectoryURL.appendingPathComponent("mask.png")
            )
        }

        return ScreenshotFrameFixture(
            temporaryDirectory: temporaryDirectory,
            sdkRootURL: sdkRootURL,
            avdDirectoryURL: avdDirectoryURL,
            screenshotData: try verticallySplitPNGData(width: 4, height: 8)
        )
    }

    static func pngData(
        width: Int,
        height: Int,
        red: CGFloat,
        green: CGFloat,
        blue: CGFloat
    ) throws -> Data {
        guard let context = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw ScreenshotFrameFixtureError.unableToCreateImage
        }
        context.setFillColor(CGColor(red: red, green: green, blue: blue, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        guard let filledImage = context.makeImage() else {
            throw ScreenshotFrameFixtureError.unableToCreateImage
        }

        return try encodedPNGData(from: filledImage)
    }

    static func verticallySplitPNGData(width: Int, height: Int) throws -> Data {
        guard let context = CGContext(
            data: nil,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw ScreenshotFrameFixtureError.unableToCreateImage
        }
        context.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: height / 2, width: width, height: height / 2))
        context.setFillColor(CGColor(red: 0, green: 0, blue: 1, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height / 2))
        guard let image = context.makeImage() else {
            throw ScreenshotFrameFixtureError.unableToCreateImage
        }

        return try encodedPNGData(from: image)
    }

    private static func displayMaskPNGData(includesInteriorCutout: Bool) throws -> Data {
        guard let context = CGContext(
            data: nil,
            width: 4,
            height: 8,
            bitsPerComponent: 8,
            bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else {
            throw ScreenshotFrameFixtureError.unableToCreateImage
        }
        context.clear(CGRect(x: 0, y: 0, width: 4, height: 8))
        context.setFillColor(CGColor(red: 0, green: 0, blue: 0, alpha: 0.5))
        context.fill(CGRect(x: 2, y: 0, width: 1, height: 8))
        if includesInteriorCutout {
            context.fill(CGRect(x: 1, y: 4, width: 1, height: 1))
        }
        guard let image = context.makeImage() else {
            throw ScreenshotFrameFixtureError.unableToCreateImage
        }
        return try encodedPNGData(from: image)
    }

    private static func encodedPNGData(from image: CGImage) throws -> Data {
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(
            data,
            UTType.png.identifier as CFString,
            1,
            nil
        ) else {
            throw ScreenshotFrameFixtureError.unableToEncodeImage
        }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else {
            throw ScreenshotFrameFixtureError.unableToEncodeImage
        }
        return data as Data
    }
}

private enum ScreenshotFrameFixtureError: Error {
    case unableToCreateImage
    case unableToEncodeImage
}
