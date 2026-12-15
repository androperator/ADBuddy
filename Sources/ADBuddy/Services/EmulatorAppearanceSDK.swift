import CryptoKit
import Foundation
import ADBuddyCore

/// Owns the private SDK copy used by ADBuddy's optional windowed appearance.
struct EmulatorAppearanceSDK {
    let directory: URL
    let sdk: AndroidSDK
    private let source: URL
    private var root: URL { directory.appendingPathComponent("sdk", isDirectory: true) }
    private var enabled: URL { directory.appendingPathComponent("enabled") }

    init(stock: AndroidSDK, storage: URL? = nil) throws {
        source = URL(fileURLWithPath: stock.rootPath, isDirectory: true).resolvingSymlinksInPath()
        let emulator = source.appendingPathComponent("emulator", isDirectory: true)
        let backend = emulator.appendingPathComponent("qemu/darwin-aarch64/qemu-system-aarch64")
        let properties = try Data(contentsOf: emulator.appendingPathComponent("source.properties"))
        let binary = try Data(contentsOf: backend, options: .mappedIfSafe)
        var fingerprint = SHA256()
        fingerprint.update(data: Data(source.path.utf8))
        fingerprint.update(data: properties)
        fingerprint.update(data: binary)
        let support = storage ?? FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Application Support/ADBuddy/EmulatorAppearance", isDirectory: true)
        directory = support.appendingPathComponent(fingerprint.finalize().map { String(format: "%02x", $0) }.joined())
        sdk = AndroidSDK(rootPath: directory.appendingPathComponent("sdk").path,
                         adbPath: stock.adbPath, source: stock.source)
    }

    var isEnabled: Bool { FileManager.default.fileExists(atPath: enabled.path) }
    var backupDirectory: String { directory.appendingPathComponent("backups").path }

    func prepare() throws {
        let files = FileManager.default
        if files.fileExists(atPath: root.path) { return }
        try files.createDirectory(at: directory, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        let staging = directory.appendingPathComponent("prepare-\(UUID())", isDirectory: true)
        try files.createDirectory(at: staging, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? files.removeItem(at: staging) }
        for entry in try files.contentsOfDirectory(at: source, includingPropertiesForKeys: nil) {
            let destination = staging.appendingPathComponent(entry.lastPathComponent)
            if entry.lastPathComponent == "emulator" {
                try files.copyItem(at: entry, to: destination)
            } else {
                try files.createSymbolicLink(at: destination, withDestinationURL: entry)
            }
        }
        do {
            try files.moveItem(at: staging, to: root)
        } catch CocoaError.fileWriteFileExists {
            // Another settings operation finished preparing the same SDK.
        }
    }

    func enable() throws {
        try Data().write(to: enabled, options: .atomic)
    }

    func disable() throws {
        if isEnabled { try FileManager.default.removeItem(at: enabled) }
    }
}
