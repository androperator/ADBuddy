import ADBuddyCore
import Foundation
import Observation

@MainActor
@Observable
final class EmulatorCreationStore {
    var name = ""
    var hardwareType: EmulatorHardwareType = .phone
    var profileID = ""
    var imageID = ""
    var storageGB = "24"
    private(set) var profiles: [EmulatorHardwareProfile] = []
    private(set) var images: [EmulatorSystemImage] = []
    private(set) var isBusy = false
    private(set) var activity = ""
    private(set) var errorMessage: String?
    /// The SDK lacks the tools that create emulators.
    private(set) var needsCommandLineTools = false
    private(set) var isLoadingCatalog = false
    private(set) var isCreating = false
    var isReady: Bool { tools != nil }
    /// This image is not installed, and downloading it accepts the licenses of the Android SDK.
    /// Nothing happens before the person has done that.
    var imageToLicense: EmulatorSystemImage?
    private(set) var createdName: String?
    private(set) var catalogError: String?
    private var tools: EmulatorToolchain?
    private let emulators: EmulatorCreating

    init(emulators: EmulatorCreating = CommandLineTool()) {
        self.emulators = emulators
    }

    var availableHardwareTypes: [EmulatorHardwareType] {
        EmulatorHardwareType.allCases.filter { type in type == .androidAuto || profiles.contains { $0.hardwareType == type } }
    }
    var availableProfiles: [EmulatorHardwareProfile] { profiles.filter { $0.hardwareType == hardwareType } }
    var selectedProfile: EmulatorHardwareProfile? { availableProfiles.first { $0.id == profileID } }
    private var suggestedName = ""

    func selectHardwareType() {
        if !availableProfiles.contains(where: { $0.id == profileID }) {
            profileID = availableProfiles.first(where: { $0.id == "pixel_7" })?.id ?? availableProfiles.first?.id ?? ""
        }
        selectProfile()
    }
    var availableImages: [EmulatorSystemImage] { EmulatorImageSelection.images(images, for: selectedProfile) }
    var selectedImage: EmulatorSystemImage? { availableImages.first { $0.id == imageID } }

    func validationMessage(existingNames: Set<String>) -> String? {
        guard let profile = selectedProfile, let image = selectedImage else { return "Choose a hardware profile and an image." }
        do {
            try request(profile, image).validate(existingNames: existingNames)
            return nil
        } catch { return error.localizedDescription }
    }

    private func request(_ profile: EmulatorHardwareProfile, _ image: EmulatorSystemImage) -> EmulatorCreationRequest {
        .init(name: name, profileID: profile.id, imageID: image.id, storageGB: Int(storageGB) ?? 0)
    }

    func selectProfile() {
        if !availableImages.contains(where: { $0.id == imageID }) { imageID = availableImages.first?.id ?? "" }
        updateSuggestedName()
    }

    func updateSuggestedName() {
        let shouldSuggest = name.isEmpty || name == suggestedName
        if let profile = selectedProfile, let image = selectedImage {
            suggestedName = "\(profile.name)_API_\(image.platform)"
                .replacingOccurrences(of: "[^A-Za-z0-9_.-]", with: "_", options: .regularExpression)
        } else {
            suggestedName = ""
        }
        if shouldSuggest { name = suggestedName }
    }

    func load(sdk: AndroidSDK?, javaHome: String) async {
        guard !isBusy, !isLoadingCatalog else { return }
        isBusy = true
        errorMessage = nil
        needsCommandLineTools = false
        tools = nil
        profiles = []
        images = []
        catalogError = nil
        guard let sdk else {
            isBusy = false
            errorMessage = "Install an Android SDK with ADB before creating an emulator."
            return
        }
        let tools = EmulatorToolchain(sdk: sdk, javaHome: javaHome)
        do {
            profiles = try await emulators.hardwareProfiles(with: tools).get()
            images = try await emulators.systemImages(includingDownloads: false, with: tools).get()
        } catch {
            isBusy = false
            needsCommandLineTools = error.code == "ANDROID_SDK_TOOL_MISSING"
            errorMessage = needsCommandLineTools
                ? "In Android Studio, open SDK Manager → SDK Tools and install Android SDK Command-line Tools (latest) for this SDK. Then choose Check Again.\n\nSDK: \(sdk.rootPath)\n\(error.message)"
                : error.message
            return
        }
        self.tools = tools
        if !availableHardwareTypes.contains(hardwareType) { hardwareType = availableHardwareTypes.first ?? .phone }
        selectHardwareType()
        isBusy = false
        await fetchFullCatalog(with: tools)
    }

    func loadDownloadableImages() async {
        guard !isBusy, !isLoadingCatalog, let tools else { return }
        await fetchFullCatalog(with: tools)
    }

    private func fetchFullCatalog(with tools: EmulatorToolchain) async {
        isLoadingCatalog = true
        defer { isLoadingCatalog = false }
        catalogError = nil
        switch await emulators.systemImages(includingDownloads: true, with: tools) {
        case .success(let catalog):
            // Retain installed choices even if the remote catalog omits them.
            let installed = images.filter(\.installed)
            let installedIDs = Set(installed.map(\.id))
            images = installed + catalog.filter { !installedIDs.contains($0.id) }
            selectProfile()
        case .failure(let error):
            catalogError = "Could not load downloadable images. Installed images are still available. " + error.message
        }
    }

    /// Asks through `imageToLicense` if the image has to be downloaded. Then call this again with
    /// that image's ID, once the person has accepted the licenses for it.
    func create(
        existingNames: Set<String>, licensesAcceptedFor licensedID: String? = nil, didCreate: (String?) -> Void
    ) async {
        guard !isBusy, createdName == nil, let tools, let profile = selectedProfile, let image = selectedImage else { return }
        if let message = validationMessage(existingNames: existingNames) { errorMessage = message; return }
        guard image.installed || image.id == licensedID else {
            imageToLicense = image
            return
        }
        isBusy = true
        errorMessage = nil
        isCreating = true
        defer { isCreating = false; isBusy = false }
        let request = request(profile, image)
        do {
            if !image.installed {
                activity = "Downloading \(image.title)…"
                try await emulators.installSystemImageAcceptingLicenses(image.id, with: tools).get()
                // It stays, whatever comes next.
                if let index = images.firstIndex(where: { $0.id == image.id }) { images[index].installed = true }
            }
            activity = "Creating emulator…"
            try await emulators.createEmulator(request, with: tools).get()
            createdName = request.name
            didCreate(request.name)
        } catch {
            errorMessage = error.localizedDescription
            // It was removed meanwhile. Trying again asks whether to download it.
            if error.code == "SYSTEM_IMAGE_NOT_INSTALLED", let index = images.firstIndex(where: { $0.id == image.id }) {
                images[index].installed = false
            }
            didCreate(nil) // Reconcile partial creation rather than assuming failure left nothing behind.
            AppLogger.emulator.error("Emulator creation failed")
        }
    }
}
