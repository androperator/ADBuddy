import AVFoundation
import CoreGraphics

/// A blue screen of 64 x 128 pixels, for one second unless told otherwise.
enum TestVideo {
    static func write(
        to outputURL: URL,
        pictures: [CMTime] = [.zero, CMTime(value: 1, timescale: 2)],
        end: CMTime? = nil
    ) async throws {
        let writer = try AVAssetWriter(outputURL: outputURL, fileType: .mp4)
        let writerInput = AVAssetWriterInput(
            mediaType: .video,
            outputSettings: [
                AVVideoCodecKey: AVVideoCodecType.h264,
                AVVideoWidthKey: 64,
                AVVideoHeightKey: 128,
            ]
        )
        let pixelBufferAdaptor = AVAssetWriterInputPixelBufferAdaptor(
            assetWriterInput: writerInput,
            sourcePixelBufferAttributes: [
                kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
                kCVPixelBufferWidthKey as String: 64,
                kCVPixelBufferHeightKey as String: 128,
            ]
        )
        guard writer.canAdd(writerInput) else {
            throw TestVideoWriterError.unableToAddInput
        }
        writer.add(writerInput)
        guard writer.startWriting() else {
            throw writer.error ?? TestVideoWriterError.unableToStart
        }
        writer.startSession(atSourceTime: .zero)

        for presentationTime in pictures {
            while !writerInput.isReadyForMoreMediaData {
                try await Task.sleep(for: .milliseconds(5))
            }
            guard let pixelBuffer = makeTestPixelBuffer() else {
                throw TestVideoWriterError.unableToCreatePixelBuffer
            }
            guard pixelBufferAdaptor.append(pixelBuffer, withPresentationTime: presentationTime) else {
                throw writer.error ?? TestVideoWriterError.unableToAppendFrame
            }
        }
        writerInput.markAsFinished()
        if let end { writer.endSession(atSourceTime: end) }
        await writer.finishWriting()
        guard writer.status == .completed else {
            throw writer.error ?? TestVideoWriterError.unableToFinish
        }
    }

    private static func makeTestPixelBuffer() -> CVPixelBuffer? {
        var pixelBuffer: CVPixelBuffer?
        let status = CVPixelBufferCreate(
            kCFAllocatorDefault,
            64,
            128,
            kCVPixelFormatType_32BGRA,
            [kCVPixelBufferCGImageCompatibilityKey as String: true] as CFDictionary,
            &pixelBuffer
        )
        guard status == kCVReturnSuccess,
              let pixelBuffer else {
            return nil
        }

        CVPixelBufferLockBaseAddress(pixelBuffer, [])
        defer {
            CVPixelBufferUnlockBaseAddress(pixelBuffer, [])
        }
        guard let context = CGContext(
            data: CVPixelBufferGetBaseAddress(pixelBuffer),
            width: 64,
            height: 128,
            bitsPerComponent: 8,
            bytesPerRow: CVPixelBufferGetBytesPerRow(pixelBuffer),
            space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.noneSkipFirst.rawValue
        ) else {
            return nil
        }
        context.setFillColor(CGColor(red: 0.1, green: 0.5, blue: 0.9, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: 64, height: 128))
        return pixelBuffer
    }
}

private enum TestVideoWriterError: Error {
    case unableToAddInput
    case unableToStart
    case unableToCreatePixelBuffer
    case unableToAppendFrame
    case unableToFinish
}
