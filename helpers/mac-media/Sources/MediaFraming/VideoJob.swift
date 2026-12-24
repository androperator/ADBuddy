import Foundation

/// Draws a frame around one clip, for the `adbuddy` command.
public struct VideoJob: Decodable, Sendable {
    let input: String
    /// In a folder that `adbuddy` owns. After a failure it removes what is there.
    let output: String
    let frame: Job.Frame
    let label: String?

    public init(json: Data) throws(Job.Failure) {
        self = try Job.read(json)
    }

    /// Returns the kind of frame.
    public func run() async throws(Job.Failure) -> String {
        let framer = VideoFramer(skinsURL: frame.skinsURL, avdURL: frame.avdURL)
        let result = await framer.frame(
            clip: URL(fileURLWithPath: input),
            to: URL(fileURLWithPath: output),
            label: label
        )
        switch result {
        case .success(let usesSkin):
            return Job.kind(usesSkin: usesSkin)
        case .failure(let message):
            throw Job.Failure(step: "frame", message: message)
        case .cancelled:
            throw Job.Failure(step: "frame", message: "Canceled.")
        }
    }
}
