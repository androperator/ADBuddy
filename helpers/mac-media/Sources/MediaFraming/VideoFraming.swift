@preconcurrency import AVFoundation
import CoreGraphics
import CoreImage
import CoreText
import Foundation

public enum VideoFramingResult: Equatable, Sendable {
    case success(usesSkin: Bool)
    case failure(String)
    case cancelled
}

struct ScreenRecordingFrameGeometry: Equatable {
    let canvasSize: CGSize
    let videoRect: CGRect
    let screenCornerRadius: CGFloat

    static func generic(for videoSize: CGSize) -> ScreenRecordingFrameGeometry? {
        guard videoSize.width > 0, videoSize.height > 0 else {
            return nil
        }

        let bezel = max(20, Int((min(videoSize.width, videoSize.height) * 0.045).rounded()))
        let canvasSize = CGSize(
            width: evenRounded(videoSize.width + CGFloat(bezel * 2)),
            height: evenRounded(videoSize.height + CGFloat(bezel * 2))
        )
        let outerCornerRadius = CGFloat(max(bezel * 2, 28))
        let topLeftDisplayRect = CGRect(
            x: CGFloat(bezel),
            y: CGFloat(bezel),
            width: videoSize.width,
            height: videoSize.height
        )
        return ScreenRecordingFrameGeometry(
            canvasSize: canvasSize,
            videoRect: bottomLeftRect(forTopLeftRect: topLeftDisplayRect, canvasHeight: canvasSize.height),
            screenCornerRadius: max(0, outerCornerRadius - CGFloat(bezel))
        )
    }

    static func sdk(
        layout: AndroidSDKSkinFrameLayout,
        videoSize: CGSize
    ) -> (geometry: ScreenRecordingFrameGeometry, scale: CGFloat)? {
        guard videoSize.width > 0,
              videoSize.height > 0,
              layout.displayRect.width > 0,
              layout.displayRect.height > 0 else {
            return nil
        }

        let scaleX = videoSize.width / layout.displayRect.width
        let scaleY = videoSize.height / layout.displayRect.height
        guard abs(scaleX - scaleY) < 0.002 else {
            return nil
        }

        let canvasSize = CGSize(
            width: evenRounded(layout.canvasSize.width * scaleX),
            height: evenRounded(layout.canvasSize.height * scaleX)
        )
        // Between two pixels, the whole clip would be blurred.
        let topLeftDisplayRect = CGRect(
            x: (layout.displayRect.origin.x * scaleX).rounded(),
            y: (layout.displayRect.origin.y * scaleX).rounded(),
            width: videoSize.width,
            height: videoSize.height
        )
        return (
            ScreenRecordingFrameGeometry(
                canvasSize: canvasSize,
                videoRect: bottomLeftRect(
                    forTopLeftRect: topLeftDisplayRect,
                    canvasHeight: canvasSize.height
                ),
                screenCornerRadius: layout.displayCornerRadius * scaleX
            ),
            scaleX
        )
    }

    private static func bottomLeftRect(forTopLeftRect rect: CGRect, canvasHeight: CGFloat) -> CGRect {
        CGRect(
            x: rect.origin.x,
            y: canvasHeight - rect.origin.y - rect.height,
            width: rect.width,
            height: rect.height
        )
    }

    private static func evenRounded(_ value: CGFloat) -> CGFloat {
        let rounded = max(2, Int(value.rounded(.up)))
        return CGFloat(rounded.isMultiple(of: 2) ? rounded : rounded + 1)
    }
}

/// Draws a frame around a clip, and a label on it.
public struct VideoFramer: Sendable {
    private let skinsURL: URL?
    private let avdURL: URL?

    /// A skin that fits is used if both folders are given. Otherwise the frame is generic.
    public init(skinsURL: URL?, avdURL: URL?) {
        self.skinsURL = skinsURL
        self.avdURL = avdURL
    }

    /// Unless this succeeds, what is at `outputURL` is not a whole video.
    public func frame(clip inputURL: URL, to outputURL: URL, label: String?) async -> VideoFramingResult {
        do {
            guard let clip = try await Clip(AVURLAsset(url: inputURL)) else {
                return .failure("The saved recording has no picture.")
            }
            let skin = await skinFrame(videoSize: clip.size, label: label)
            guard let frame = skin ?? genericFrame(videoSize: clip.size, label: label) else {
                return .failure("Could not prepare a device frame for the saved recording.")
            }
            try await FramedClip(clip: clip, frame: frame).write(to: outputURL)
            return .success(usesSkin: skin != nil)
        } catch is CancellationError {
            return .cancelled
        } catch {
            return .failure("macOS could not draw the frame: \(error.localizedDescription)")
        }
    }

    // MARK: The frame

    private func skinFrame(videoSize: CGSize, label: String?) async -> Frame? {
        guard let skinsURL, let avdURL,
              let layout = await AndroidSDKSkinResolver(skinsURL: skinsURL, avdURL: avdURL).matchingLayout(
                  displayWidth: Int(videoSize.width.rounded()),
                  displayHeight: Int(videoSize.height.rounded())
              ),
              let (geometry, scale) = ScreenRecordingFrameGeometry.sdk(layout: layout, videoSize: videoSize),
              let backdrop = AndroidSDKSkinFrameRenderer.backdropImage(using: layout, scale: scale)
        else { return nil }
        let mask = AndroidSDKSkinFrameRenderer.displayMaskImage(using: layout, scale: scale)
        let overlay = AndroidSDKSkinFrameRenderer.overlayImage(using: layout, scale: scale)
        return frame(geometry, mask: mask, overlay: overlay, label: label) { context, canvas in
            context.draw(backdrop, in: Self.place(backdrop, in: canvas))
        }
    }

    private func genericFrame(videoSize: CGSize, label: String?) -> Frame? {
        guard let geometry = ScreenRecordingFrameGeometry.generic(for: videoSize) else { return nil }
        let radius = max(geometry.screenCornerRadius * 2, geometry.screenCornerRadius + 1)
        return frame(geometry, mask: nil, overlay: nil, label: label) { context, canvas in
            context.setFillColor(CGColor(gray: 0.03, alpha: 1))
            context.addPath(CGPath(roundedRect: canvas, cornerWidth: radius, cornerHeight: radius, transform: nil))
            context.fillPath()
        }
    }

    /// Everything but the video, with a hole for it.
    private func frame(
        _ geometry: ScreenRecordingFrameGeometry,
        mask: CGImage?,
        overlay: CGImage?,
        label: String?,
        drawDevice: (CGContext, CGRect) -> Void
    ) -> Frame? {
        let canvas = CGRect(origin: .zero, size: geometry.canvasSize)
        guard let context = ImageCanvas.makeContext(
            width: Int(canvas.width.rounded()),
            height: Int(canvas.height.rounded())
        ) else { return nil }
        // A video has no transparency.
        context.setFillColor(CGColor(gray: 0, alpha: 1))
        context.fill(canvas)
        drawDevice(context, canvas)

        context.saveGState()
        context.setBlendMode(.destinationOut)
        // Also with a mask, which can leave the outermost corners open.
        context.addPath(CGPath(
            roundedRect: geometry.videoRect,
            cornerWidth: geometry.screenCornerRadius,
            cornerHeight: geometry.screenCornerRadius,
            transform: nil
        ))
        context.clip()
        if let mask {
            context.draw(mask, in: Self.place(mask, in: canvas))
        } else {
            context.fill(canvas)
        }
        context.restoreGState()

        if let overlay { context.draw(overlay, in: Self.place(overlay, in: canvas)) }
        if let label { draw(label: label, in: context, canvasSize: canvas.size) }
        return context.makeImage().map { Frame(image: $0, videoRect: geometry.videoRect) }
    }

    /// At the top. The canvas can be a pixel larger, as videos need an even size.
    private static func place(_ image: CGImage, in canvas: CGRect) -> CGRect {
        CGRect(x: 0, y: canvas.height - CGFloat(image.height), width: CGFloat(image.width), height: CGFloat(image.height))
    }

    private func draw(label text: String, in context: CGContext, canvasSize: CGSize) {
        let shortestSide = min(canvasSize.width, canvasSize.height)
        let outerMargin: CGFloat = 4
        let labelPadding = max(10, shortestSide * 0.012)
        let fontSize = max(20, shortestSide * 0.032)
        let font = CTFontCreateUIFontForLanguage(.system, fontSize, nil)
            ?? CTFontCreateWithName("HelveticaNeue-Medium" as CFString, fontSize, nil)
        let attributedText = NSAttributedString(
            string: text,
            attributes: [
                kCTFontAttributeName as NSAttributedString.Key: font,
                kCTForegroundColorAttributeName as NSAttributedString.Key: CGColor(gray: 1, alpha: 1),
            ]
        )
        let line = CTLineCreateWithAttributedString(attributedText)
        let textBounds = CTLineGetBoundsWithOptions(line, .useGlyphPathBounds)
        let labelRect = CGRect(
            x: outerMargin,
            y: canvasSize.height - outerMargin - textBounds.height - labelPadding * 2,
            width: textBounds.width + labelPadding * 2,
            height: textBounds.height + labelPadding * 2
        )

        context.setFillColor(CGColor(gray: 0, alpha: 0.7))
        context.addPath(CGPath(
            roundedRect: labelRect,
            cornerWidth: labelPadding,
            cornerHeight: labelPadding,
            transform: nil
        ))
        context.fillPath()
        context.setFillColor(CGColor(gray: 1, alpha: 1))
        context.textPosition = CGPoint(
            x: labelRect.minX + labelPadding - textBounds.origin.x,
            y: labelRect.minY + labelPadding - textBounds.origin.y
        )
        CTLineDraw(line, context)
    }
}

private struct Frame {
    let image: CGImage
    /// From the bottom left, as Core Graphics and Core Image count.
    let videoRect: CGRect
}

/// The recording as it is.
private struct Clip {
    let asset: AVAsset
    let track: AVAssetTrack
    /// As it is seen, which is not how it is stored if it is turned.
    let size: CGSize
    let transform: CGAffineTransform
    let length: CMTime
    let timescale: CMTimeScale
    let bitRate: Float

    /// Nil if there is nothing to see.
    init?(_ asset: AVAsset) async throws {
        guard let track = try await asset.loadTracks(withMediaType: .video).first else { return nil }
        self.asset = asset
        self.track = track
        let (stored, turn) = try await track.load(.naturalSize, .preferredTransform)
        let seen = CGRect(origin: .zero, size: stored).applying(turn).standardized
        size = seen.size
        // Videos count from the top left, and Core Image from the bottom left.
        transform = CGAffineTransform(translationX: 0, y: stored.height).scaledBy(x: 1, y: -1)
            .concatenating(turn)
            .concatenating(CGAffineTransform(translationX: -seen.minX, y: -seen.minY))
            .concatenating(CGAffineTransform(scaleX: 1, y: -1))
            .concatenating(CGAffineTransform(translationX: 0, y: seen.height))
        length = try await asset.load(.duration)
        (timescale, bitRate) = try await track.load(.naturalTimeScale, .estimatedDataRate)
        guard length.isNumeric, length > .zero, size.width > 0, size.height > 0 else { return nil }
    }
}

/// Draws every picture of the clip into the frame, and shows it when the clip does.
///
/// `AVAssetExportSession` would be shorter, but the times, the length and the colors of what it
/// makes are not those of the clip.
private struct FramedClip {
    let clip: Clip
    let frame: Frame

    func write(to url: URL) async throws {
        let reader = try AVAssetReader(asset: clip.asset)
        let pictures = AVAssetReaderTrackOutput(track: clip.track, outputSettings: Self.pixels)
        pictures.alwaysCopiesSampleData = false
        reader.add(pictures)

        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: videoSettings)
        input.expectsMediaDataInRealTime = false
        input.mediaTimeScale = clip.timescale
        writer.movieTimeScale = clip.timescale
        writer.shouldOptimizeForNetworkUse = false
        let canvas = Self.pixels.merging([
            kCVPixelBufferWidthKey as String: frame.image.width,
            kCVPixelBufferHeightKey as String: frame.image.height,
        ]) { $1 }
        let output = AVAssetWriterInputPixelBufferAdaptor(assetWriterInput: input, sourcePixelBufferAttributes: canvas)
        writer.add(input)
        guard writer.startWriting() else { throw writer.error ?? Failure() }
        defer {
            reader.cancelReading()
            if writer.status == .writing { writer.cancelWriting() }
        }
        guard reader.startReading() else { throw reader.error ?? Failure() }
        writer.startSession(atSourceTime: .zero)

        func add(_ picture: CVPixelBuffer, at time: CMTime) async throws {
            while !input.isReadyForMoreMediaData {
                guard writer.status == .writing else { throw writer.error ?? Failure() }
                try await Task.sleep(for: .milliseconds(1))
            }
            try Task.checkCancellation()
            guard output.append(picture, withPresentationTime: time) else { throw writer.error ?? Failure() }
        }

        let painter = Painter(clip: clip, frame: frame)
        var last: (picture: CVPixelBuffer, time: CMTime)?
        while let sample = pictures.copyNextSampleBuffer() {
            guard let picture = CMSampleBufferGetImageBuffer(sample) else { continue }
            let time = CMSampleBufferGetPresentationTimeStamp(sample)
            guard let framed = painter.draw(picture, from: output.pixelBufferPool) else { throw Failure() }
            try await add(framed, at: time)
            last = (framed, time)
        }
        guard reader.status == .completed, let last else { throw reader.error ?? Failure() }

        // The file does not say how long the last picture is shown, and AVAssetWriter puts the
        // length of the one before. Shown as two that take equally long, that is right.
        let left = clip.length - last.time
        let half = CMTimeMultiplyByRatio(left, multiplier: 1, divisor: 2)
        if half > .zero { try await add(last.picture, at: last.time + half) }
        input.markAsFinished()
        writer.endSession(atSourceTime: clip.length)
        await writer.finishWriting()
        guard writer.status == .completed else { throw writer.error ?? Failure() }
    }

    private static let pixels: [String: any Sendable] = [
        kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
        kCVPixelBufferMetalCompatibilityKey as String: true,
    ]

    private var videoSettings: [String: Any] {
        let (width, height) = (frame.image.width, frame.image.height)
        return [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: width,
            AVVideoHeightKey: height,
            AVVideoCompressionPropertiesKey: [
                // Encoding again costs quality. Where little moves, much less is used.
                AVVideoAverageBitRateKey: max(Int(clip.bitRate * 1.5), width * height * 5),
                AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
                AVVideoAllowFrameReorderingKey: false,
            ],
        ]
    }

    private struct Failure: LocalizedError {
        var errorDescription: String? { "The video could not be written." }
    }
}

private struct Painter {
    private let context: CIContext
    private let front: CIImage
    private let canvas: CGRect
    private let transform: CGAffineTransform

    init(clip: Clip, frame: Frame) {
        // Without color spaces, colors go through as they are.
        context = CIContext(options: [
            .workingColorSpace: NSNull(), .outputColorSpace: NSNull(), .cacheIntermediates: false,
        ])
        front = CIImage(cgImage: frame.image, options: [.colorSpace: NSNull()])
        canvas = front.extent
        let place = frame.videoRect
        transform = clip.transform
            .concatenating(CGAffineTransform(
                scaleX: place.width / clip.size.width,
                y: place.height / clip.size.height
            ))
            .concatenating(CGAffineTransform(translationX: place.minX, y: place.minY))
    }

    func draw(_ picture: CVPixelBuffer, from pool: CVPixelBufferPool?) -> CVPixelBuffer? {
        var buffer: CVPixelBuffer?
        guard let pool, CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer) == kCVReturnSuccess,
              let buffer else { return nil }
        // They say what its colors mean, which is still so.
        CVBufferPropagateAttachments(picture, buffer)
        let video = CIImage(cvPixelBuffer: picture, options: [.colorSpace: NSNull()]).transformed(by: transform)
        let whole = front.composited(over: video).composited(over: CIImage(color: .black)).cropped(to: canvas)
        context.render(whole, to: buffer, bounds: canvas, colorSpace: nil)
        return buffer
    }
}
