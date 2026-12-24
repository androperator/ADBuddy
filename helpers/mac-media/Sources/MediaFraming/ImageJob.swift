import Foundation

/// Draws on a captured image, in a folder that the `adbuddy` command owns.
///
/// The folder holds `capture.png`. This adds `labeled.png` if there is a label, `output.png`,
/// and `half.png` if a copy of half the size is wanted.
public struct ImageJob: Decodable, Sendable {
    let folder: String
    let frame: Job.Frame?
    let label: String?
    let halfSize: Bool

    public init(json: Data) throws(Job.Failure) {
        self = try Job.read(json)
    }

    /// Returns the kind of frame.
    public func run() async throws(Job.Failure) -> String? {
        guard let capture = try? Data(contentsOf: url("capture.png")) else {
            throw Job.Failure(step: "helper", message: "Could not read the captured image.")
        }
        let labeled = try withLabel(capture)
        if label != nil {
            try save(labeled, "labeled.png")
        }

        var output = labeled
        var kind: String?
        if let frame {
            let renderer = ScreenshotFrameRenderer(skinsURL: frame.skinsURL, avdURL: frame.avdURL)
            guard let framed = await renderer.framedPNG(from: capture) else {
                throw Job.Failure(step: "frame", message: "Could not add a frame.")
            }
            // The label goes on last, so that the frame does not cover it.
            output = try withLabel(framed.png)
            kind = Job.kind(usesSkin: framed.usesSkin)
        }
        try save(output, "output.png")

        if halfSize {
            guard let half = ScreenshotImageResizer.fiftyPercentPNG(from: output) else {
                throw Job.Failure(step: "halfSize", message: "Could not make a copy of half the size.")
            }
            try save(half, "half.png")
        }
        return kind
    }

    private func withLabel(_ image: Data) throws(Job.Failure) -> Data {
        guard let label else {
            return image
        }
        guard let labeled = ScreenshotDeviceDetailsOverlayRenderer.overlay(text: label, on: image) else {
            throw Job.Failure(step: "label", message: "Could not add the label.")
        }
        return labeled
    }

    private func save(_ image: Data, _ name: String) throws(Job.Failure) {
        do {
            try image.write(to: url(name))
        } catch {
            throw Job.Failure(step: "helper", message: error.localizedDescription)
        }
    }

    private func url(_ name: String) -> URL {
        URL(fileURLWithPath: folder, isDirectory: true).appendingPathComponent(name)
    }
}
