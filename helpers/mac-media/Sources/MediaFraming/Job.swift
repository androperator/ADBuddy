import Foundation

/// What the `adbuddy` command asks for. It and `adbuddy-media` always come together, and
/// `version` is how they notice if they do not.
public enum Job {
    public static let version = 1

    public struct Frame: Decodable, Sendable {
        /// The SDK's `skins` folder and the AVD's folder, for a skin that fits.
        let skins: String?
        let avd: String?

        var skinsURL: URL? {
            skins.map { URL(fileURLWithPath: $0, isDirectory: true) }
        }

        var avdURL: URL? {
            avd.map { URL(fileURLWithPath: $0, isDirectory: true) }
        }
    }

    public struct Failure: Error, Equatable {
        public let step: String
        public let message: String

        public init(step: String, message: String) {
            self.step = step
            self.message = message
        }
    }

    private struct Head: Decodable {
        let version: Int
    }

    static func read<Wishes: Decodable>(_ json: Data) throws(Failure) -> Wishes {
        guard (try? JSONDecoder().decode(Head.self, from: json))?.version == version,
              let wishes = try? JSONDecoder().decode(Wishes.self, from: json) else {
            throw Failure(step: "helper", message: "This adbuddy-media belongs to another adbuddy.")
        }
        return wishes
    }

    static func kind(usesSkin: Bool) -> String {
        usesSkin ? "skin" : "generic"
    }
}
