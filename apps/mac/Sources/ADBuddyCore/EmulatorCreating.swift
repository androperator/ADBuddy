import Foundation

/// A device to create an emulator like, as the SDK defines it.
public struct EmulatorHardwareProfile: Decodable, Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String
    public let manufacturer: String?
    /// The kind of system image that it needs, if that is a special one.
    public let tag: String?

    public init(id: String, name: String, manufacturer: String? = nil, tag: String? = nil) {
        self.id = id
        self.name = name
        self.manufacturer = manufacturer
        self.tag = tag
    }
}

public struct EmulatorSystemImage: Decodable, Identifiable, Equatable, Sendable {
    /// Its SDK package, such as `system-images;android-36;google_apis;arm64-v8a`.
    public let id: String
    /// Text, because previews and minor versions are not whole numbers.
    public let apiLevel: String
    public let tag: String
    public let abi: String
    public let description: String
    public var installed: Bool

    public init(id: String, apiLevel: String, tag: String, abi: String, description: String, installed: Bool) {
        self.id = id
        self.apiLevel = apiLevel
        self.tag = tag
        self.abi = abi
        self.description = description
        self.installed = installed
    }
}

/// The SDK whose tools are used, and the Java to run them with. Blank means that the command
/// looks for one.
public struct EmulatorToolchain: Sendable {
    public let sdk: AndroidSDK
    public let javaHome: String

    public init(sdk: AndroidSDK, javaHome: String) {
        self.sdk = sdk
        self.javaHome = (javaHome.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).expandingTildeInPath
    }
}

public struct EmulatorCreationRequest: Equatable, Sendable {
    public let name: String
    public let profileID: String
    public let imageID: String
    public let storageGB: Int

    public init(name: String, profileID: String, imageID: String, storageGB: Int) {
        self.name = name
        self.profileID = profileID
        self.imageID = imageID
        self.storageGB = storageGB
    }
}

public protocol EmulatorCreating: Sendable {
    func hardwareProfiles(with tools: EmulatorToolchain) async -> Result<[EmulatorHardwareProfile], CommandLineToolError>
    func systemImages(
        includingDownloads: Bool, with tools: EmulatorToolchain
    ) async -> Result<[EmulatorSystemImage], CommandLineToolError>
    /// Only once the person at this Mac has accepted the licenses of the Android SDK for it.
    func installSystemImageAcceptingLicenses(
        _ id: String, with tools: EmulatorToolchain
    ) async -> Result<Void, CommandLineToolError>
    /// Refuses a name that is taken.
    func createEmulator(
        _ request: EmulatorCreationRequest, with tools: EmulatorToolchain
    ) async -> Result<Void, CommandLineToolError>
}
