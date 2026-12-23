import Foundation

/// Finds an existing DroidSim setup. ADBuddy never downloads or bundles it.
public struct DroidSimLocator: Sendable {
    private let homeDirectory: String
    private let isAppleSilicon: Bool
    private let directoryContents: @Sendable (String) -> [String]
    private let isExecutable: @Sendable (String) -> Bool

    public init(
        homeDirectory: String = NSHomeDirectory(),
        isAppleSilicon: Bool = DroidSimLocator.currentMacIsAppleSilicon,
        directoryContents: @escaping @Sendable (String) -> [String] = { path in
            (try? FileManager.default.contentsOfDirectory(atPath: path)) ?? []
        },
        isExecutable: @escaping @Sendable (String) -> Bool = {
            FileManager.default.isExecutableFile(atPath: $0)
        }
    ) {
        self.homeDirectory = homeDirectory
        self.isAppleSilicon = isAppleSilicon
        self.directoryContents = directoryContents
        self.isExecutable = isExecutable
    }

    /// Returns the `android-cli` path when this Mac can run DroidSim.
    public func commandLinePath() -> String? {
        guard isAppleSilicon else {
            return nil
        }

        let androidDirectory = URL(fileURLWithPath: homeDirectory).appendingPathComponent(".android")
        let commandLinePath = androidDirectory.appendingPathComponent("bin/android-cli").path
        guard isExecutable(commandLinePath) else {
            return nil
        }

        // Without an installed pack, android-cli may try to fetch one.
        let packsDirectory = androidDirectory.appendingPathComponent("cli/packs")
        let hasPack = directoryContents(packsDirectory.path).contains { version in
            isExecutable(packsDirectory.appendingPathComponent(version)
                .appendingPathComponent("apksim/bin/apksim").path)
        }
        return hasPack ? commandLinePath : nil
    }

    public static var currentMacIsAppleSilicon: Bool {
        #if arch(arm64)
        true
        #else
        false
        #endif
    }
}
