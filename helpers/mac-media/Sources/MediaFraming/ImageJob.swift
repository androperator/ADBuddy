import Foundation

/// Draws on a captured image, in a folder that the `adbuddy` command owns.
///
/// The folder holds `capture.png`. This adds `labeled.png` if there is a label, `output.png`,
/// and `half.png` if a copy of half the size is wanted.
public struct ImageJob: Decodable, Sendable {
    public static let version = 1

    public struct Frame: Decodable, Sendable {
        /// The SDK's `skins` folder and the AVD's folder, for a skin that fits.
        let skins: String?
        let avd: String?
    }

    public struct Failure: Error, Equatable {
        public let step: String
        public let message: String

        public init(step: String, message: String) {
            self.step = step
            self.message = message
        }
    }

    let folder: String
    let frame: Frame?
    let label: String?
    let halfSize: Bool

    public init(json: Data) throws(Failure) {
        struct Head: Decodable {
            let version: Int
        }
        guard (try? JSONDecoder().decode(Head.self, from: json))?.version == Self.version,
              let job = try? JSONDecoder().decode(Self.self, from: json) else {
            throw Failure(step: "helper", message: "This adbuddy-media belongs to another adbuddy.")
        }
        self = job
    }

    /// Returns the kind of frame.
    public func run() async throws(Failure) -> String? {
        guard let capture = try? Data(contentsOf: url("capture.png")) else {
            throw Failure(step: "helper", message: "Could not read the captured image.")
        }
        let labeled = try withLabel(capture)
        if label != nil {
            try save(labeled, "labeled.png")
        }

        var output = labeled
        var kind: String?
        if let frame {
            let renderer = ScreenshotFrameRenderer(
                skinsURL: frame.skins.map { URL(fileURLWithPath: $0, isDirectory: true) },
                avdURL: frame.avd.map { URL(fileURLWithPath: $0, isDirectory: true) }
            )
            guard let framed = await renderer.framedPNG(from: capture) else {
                throw Failure(step: "frame", message: "Could not add a frame.")
            }
            // The label goes on last, so that the frame does not cover it.
            output = try withLabel(framed.png)
            kind = framed.usesSkin ? "skin" : "generic"
        }
        try save(output, "output.png")

        if halfSize {
            guard let half = ScreenshotImageResizer.fiftyPercentPNG(from: output) else {
                throw Failure(step: "halfSize", message: "Could not make a copy of half the size.")
            }
            try save(half, "half.png")
        }
        return kind
    }

    private func withLabel(_ image: Data) throws(Failure) -> Data {
        guard let label else {
            return image
        }
        guard let labeled = ScreenshotDeviceDetailsOverlayRenderer.overlay(text: label, on: image) else {
            throw Failure(step: "label", message: "Could not add the label.")
        }
        return labeled
    }

    private func save(_ image: Data, _ name: String) throws(Failure) {
        do {
            try image.write(to: url(name))
        } catch {
            throw Failure(step: "helper", message: error.localizedDescription)
        }
    }

    private func url(_ name: String) -> URL {
        URL(fileURLWithPath: folder, isDirectory: true).appendingPathComponent(name)
    }
}
