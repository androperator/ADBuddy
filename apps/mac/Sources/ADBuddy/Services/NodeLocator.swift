import Foundation

/// Finds the Node.js that runs the emulator appearance tweaks. An app opened from Finder does not
/// have the PATH of a terminal.
enum NodeLocator {
    static func node(
        at path: String,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        home: URL = FileManager.default.homeDirectoryForCurrentUser,
        standardDirectories: [String] = ["/opt/homebrew/bin", "/usr/local/bin"]
    ) throws -> String {
        let files = FileManager.default
        let chosen = path.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidates: [String]
        if chosen.isEmpty {
            let nvm = home.appendingPathComponent(".nvm/versions/node")
            let versions = (try? files.contentsOfDirectory(at: nvm, includingPropertiesForKeys: nil)) ?? []
            let newestFirst = versions.sorted {
                $0.lastPathComponent.compare($1.lastPathComponent, options: .numeric) == .orderedDescending
            }
            let directories = (environment["PATH"] ?? "").split(separator: ":").map(String.init)
                + standardDirectories + [home.appendingPathComponent(".volta/bin").path]
                + newestFirst.map { $0.appendingPathComponent("bin").path }
            candidates = directories.map { "\($0)/node" }
        } else {
            candidates = [(chosen as NSString).expandingTildeInPath]
        }
        guard let node = candidates.first(where: files.isExecutableFile(atPath:)) else {
            throw EmulatorCreationError(chosen.isEmpty
                ? "Emulator tweaks need Node.js. Install it, or set its executable path above."
                : "There is no program at the Node executable path above. Correct it, or leave it blank.")
        }
        return node
    }
}
