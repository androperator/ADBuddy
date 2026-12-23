import ADBuddyCore
import Foundation

enum SDKManagerImageCatalog {
    static func parse(_ output: String, includeDownloads: Bool) throws -> [EmulatorSystemImage] {
        var section: String?
        var sawPackageSection = false
        var images: [String: EmulatorSystemImage] = [:]
        for line in output.split(whereSeparator: \.isNewline) {
            let text = line.trimmingCharacters(in: .whitespaces)
            let heading = text.lowercased()
            if ["installed packages:", "available packages:", "available updates:"].contains(heading) {
                section = heading
                sawPackageSection = true
                continue
            }
            let installed = section == "installed packages:"
            guard installed || (includeDownloads && section == "available packages:"),
                  text.hasPrefix("system-images;") || text.hasPrefix("system-images/") else { continue }
            let columns = text.contains("|")
                ? text.split(separator: "|", omittingEmptySubsequences: false)
                : text.split(separator: /\s{2,}/)
            let id = columns[0].trimmingCharacters(in: .whitespaces).replacingOccurrences(of: "/", with: ";")
            let parts = id.components(separatedBy: ";")
            guard columns.count >= 3, !columns[1].trimmingCharacters(in: .whitespaces).isEmpty,
                  !columns[2].trimmingCharacters(in: .whitespaces).isEmpty, parts.count == 4,
                  parts[1].hasPrefix("android-"), parts[1].count > "android-".count,
                  parts.dropFirst().allSatisfy({ !$0.isEmpty && !$0.contains(where: \.isWhitespace) }) else {
                throw EmulatorCreationError("Couldn’t read the Android system image entry \(text)")
            }
            guard installed || images[id] == nil else { continue }
            let platform = parts[1]
            let apiLevel = platform.wholeMatch(of: /android-([0-9]+)(?:\.[0-9]+)*(?:-ext[0-9]+)?/)
                .flatMap { Int($0.1) }
            images[id] = EmulatorSystemImage(
                id: id, platform: platform, apiLevel: apiLevel, tag: parts[2], abi: parts[3],
                description: columns[2].trimmingCharacters(in: .whitespaces), installed: installed
            )
        }
        guard sawPackageSection else {
            throw EmulatorCreationError("Couldn’t find a package list in sdkmanager’s output. Check the Android SDK Command-line Tools in SDK Manager.")
        }
        return images.values.sorted { $0.id < $1.id }
    }
}
