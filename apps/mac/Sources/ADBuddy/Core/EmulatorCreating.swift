import Foundation

/// A device to create an emulator like, as the SDK defines it.
struct EmulatorHardwareProfile: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let manufacturer: String?
    /// The kind of system image that it needs, if that is a special one.
    let tag: String?

    init(id: String, name: String, manufacturer: String? = nil, tag: String? = nil) {
        self.id = id
        self.name = name
        self.manufacturer = manufacturer
        self.tag = tag
    }
}

struct EmulatorSystemImage: Decodable, Identifiable, Equatable, Sendable {
    /// Its SDK package, such as `system-images;android-36;google_apis;arm64-v8a`.
    let id: String
    /// Text, because previews and minor versions are not whole numbers.
    let apiLevel: String
    let tag: String
    let abi: String
    let description: String
    var installed: Bool

    init(id: String, apiLevel: String, tag: String, abi: String, description: String, installed: Bool) {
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
struct EmulatorToolchain: Sendable {
    let sdk: AndroidSDK
    let javaHome: String

    init(sdk: AndroidSDK, javaHome: String) {
        self.sdk = sdk
        self.javaHome = (javaHome.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).expandingTildeInPath
    }
}

struct EmulatorCreationRequest: Equatable, Sendable {
    let name: String
    let profileID: String
    let imageID: String
    let storageGB: Int

    init(name: String, profileID: String, imageID: String, storageGB: Int) {
        self.name = name
        self.profileID = profileID
        self.imageID = imageID
        self.storageGB = storageGB
    }
}

protocol EmulatorCreating: Sendable {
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
