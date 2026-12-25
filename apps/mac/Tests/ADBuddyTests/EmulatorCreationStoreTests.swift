import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class EmulatorCreationStoreTests: XCTestCase {
    private let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/adb", source: .standardLocation)

    private func readyStore(_ emulators: TestEmulatorCreation) async -> EmulatorCreationStore {
        let store = EmulatorCreationStore(emulators: emulators)
        await store.load(sdk: sdk, javaHome: "~/java")
        return store
    }

    func testAnInstalledImageNeedsNoQuestion() async {
        let emulators = TestEmulatorCreation()
        let store = await readyStore(emulators)
        store.name = "Mine"
        store.storageGB = "12"
        var created: [String?] = []
        await store.create(existingNames: []) { created.append($0) }
        XCTAssertEqual(created, ["Mine"])
        XCTAssertEqual(store.createdName, "Mine")
        XCTAssertNil(store.imageToLicense)
        XCTAssertFalse(store.isBusy || store.isCreating)
        XCTAssertEqual(emulators.changes, [.create(.init(name: "Mine", profileID: "pixel_7", imageID: "old", storageGB: 12))])
        XCTAssertEqual(emulators.java, NSString("~/java").expandingTildeInPath)
    }

    func testNothingIsDownloadedBeforeTheLicensesAreAccepted() async {
        let emulators = TestEmulatorCreation()
        let store = await readyStore(emulators)
        store.imageID = "new"
        store.updateSuggestedName()
        await store.create(existingNames: []) { _ in XCTFail("Nothing was created") }
        XCTAssertEqual(store.imageToLicense?.id, "new")
        XCTAssertFalse(store.isBusy || store.isCreating)

        // What was accepted for another image does not count.
        store.imageToLicense = nil
        await store.create(existingNames: [], licensesAcceptedFor: "old") { _ in XCTFail("Nothing was created") }
        XCTAssertEqual(store.imageToLicense?.id, "new")
        XCTAssertEqual(emulators.changes, [])

        store.imageToLicense = nil
        await store.create(existingNames: [], licensesAcceptedFor: "new") { XCTAssertEqual($0, "Pixel_7_API_37.2") }
        XCTAssertNil(store.imageToLicense)
        XCTAssertEqual(emulators.changes, [
            .install("new"),
            .create(.init(name: "Pixel_7_API_37.2", profileID: "pixel_7", imageID: "new", storageGB: 24)),
        ])
    }

    func testAFailedDownloadCreatesNothing() async {
        let emulators = TestEmulatorCreation()
        emulators.installFailure = .init(code: "ANDROID_SYSTEM_IMAGE_INSTALL_FAILED", message: "No network.")
        let store = await readyStore(emulators)
        store.imageID = "new"
        var refreshes = 0
        await store.create(existingNames: [], licensesAcceptedFor: "new") { XCTAssertNil($0); refreshes += 1 }
        XCTAssertEqual(store.errorMessage, "No network.")
        XCTAssertEqual(refreshes, 1)
        XCTAssertEqual(emulators.changes, [.install("new")])
        XCTAssertEqual(store.selectedImage?.installed, false)
        XCTAssertFalse(store.isBusy || store.isCreating)
    }

    func testAnImageStaysInstalledIfTheRestFails() async {
        let emulators = TestEmulatorCreation()
        emulators.createFailure = .init(code: "AVD_CREATE_FAILED", message: "The disk is full.")
        let store = await readyStore(emulators)
        store.imageID = "new"
        store.name = "Mine"
        await store.create(existingNames: [], licensesAcceptedFor: "new") { XCTAssertNil($0) }
        XCTAssertEqual(store.errorMessage, "The disk is full.")
        XCTAssertNil(store.createdName)

        emulators.createFailure = nil
        await store.create(existingNames: []) { XCTAssertEqual($0, "Mine") }
        XCTAssertNil(store.imageToLicense)
        XCTAssertNil(store.errorMessage)
        XCTAssertEqual(emulators.changes.filter { $0 == .install("new") }.count, 1)
    }

    func testAnImageThatWasRemovedMeanwhileCanBeDownloadedAgain() async {
        let emulators = TestEmulatorCreation()
        emulators.createFailure = .init(code: "SYSTEM_IMAGE_NOT_INSTALLED", message: "It is gone.")
        let store = await readyStore(emulators)
        store.name = "Mine"
        await store.create(existingNames: []) { XCTAssertNil($0) }
        XCTAssertNil(store.imageToLicense)

        await store.create(existingNames: []) { _ in XCTFail("Nothing was created") }
        XCTAssertEqual(store.imageToLicense?.id, "old")
        XCTAssertFalse(emulators.changes.contains(.install("old")))
    }

    func testANameThatIsTakenChangesNothing() async {
        let emulators = TestEmulatorCreation()
        let store = await readyStore(emulators)
        store.imageID = "new"
        store.name = "Mine"
        await store.create(existingNames: ["Mine"], licensesAcceptedFor: "new") { _ in XCTFail("Nothing was created") }
        XCTAssertNotNil(store.errorMessage)
        XCTAssertEqual(emulators.changes, [])
    }

    func testMissingToolsShowWhatToInstall() async {
        let emulators = TestEmulatorCreation()
        emulators.catalogFailure = .init(code: "ANDROID_SDK_TOOL_MISSING", message: "Could not find avdmanager.")
        let store = await readyStore(emulators)
        XCTAssertTrue(store.needsCommandLineTools)
        XCTAssertTrue(store.errorMessage?.contains("SDK: /sdk\nCould not find avdmanager.") == true)
        XCTAssertFalse(store.isReady || store.isBusy)

        emulators.catalogFailure = .init(message: "No Java.")
        await store.load(sdk: sdk, javaHome: "")
        XCTAssertFalse(store.needsCommandLineTools)
        XCTAssertEqual(store.errorMessage, "No Java.")

        emulators.catalogFailure = nil
        await store.load(sdk: sdk, javaHome: "")
        XCTAssertTrue(store.isReady)
        XCTAssertNil(store.errorMessage)

        await store.load(sdk: nil, javaHome: "")
        XCTAssertFalse(store.isReady || store.isBusy)
        XCTAssertNotNil(store.errorMessage)
    }

    func testInstalledImagesRemainIfTheRestCannotBeListed() async {
        let emulators = TestEmulatorCreation()
        emulators.downloadsFailure = .init(message: "Offline.")
        let store = await readyStore(emulators)
        XCTAssertEqual(store.images.map(\.id), ["old"])
        XCTAssertEqual(store.imageID, "old")
        XCTAssertTrue(store.catalogError?.hasSuffix("Offline.") == true)
        XCTAssertNil(store.validationMessage(existingNames: []))
        XCTAssertFalse(store.isBusy)
        emulators.downloadsFailure = nil
        await store.loadDownloadableImages()
        XCTAssertNil(store.catalogError)
        XCTAssertEqual(store.images.map(\.id), ["old", "new"])
        XCTAssertEqual(store.imageID, "old")
    }

    func testInstalledImagesCanBeUsedWhileTheRestLoads() async throws {
        let emulators = TestEmulatorCreation()
        emulators.holdsDownloads = true
        let store = EmulatorCreationStore(emulators: emulators)
        let sdk = sdk
        let loading = Task { await store.load(sdk: sdk, javaHome: "") }
        while !store.isLoadingCatalog { try await Task.sleep(for: .milliseconds(1)) }
        XCTAssertTrue(store.isReady)
        XCTAssertFalse(store.isBusy)
        XCTAssertEqual(store.imageID, "old")
        XCTAssertNil(store.validationMessage(existingNames: []))
        store.name = "My_Emulator"
        emulators.holdsDownloads = false
        await loading.value
        XCTAssertEqual(store.name, "My_Emulator")
        XCTAssertFalse(store.isLoadingCatalog)
    }

    func testTheSuggestedNameFollowsTheImageUntilItIsChanged() async {
        let store = await readyStore(TestEmulatorCreation())
        XCTAssertEqual(store.name, "Pixel_7_API_35")
        store.imageID = "new"
        store.updateSuggestedName()
        XCTAssertEqual(store.name, "Pixel_7_API_37.2")
        store.name = "My_Test_Device"
        store.imageID = "old"
        store.selectProfile()
        XCTAssertEqual(store.name, "My_Test_Device")
        store.name = ""
        store.updateSuggestedName()
        XCTAssertEqual(store.name, "Pixel_7_API_35")
    }
}

/// Offers a phone, an image that is installed and one that is not.
private final class TestEmulatorCreation: EmulatorCreating, @unchecked Sendable {
    enum Change: Equatable {
        case install(String)
        case create(EmulatorCreationRequest)
    }

    // The store asks one thing after another.
    var changes: [Change] = []
    var java = ""
    var catalogFailure: CommandLineToolError?
    var downloadsFailure: CommandLineToolError?
    var installFailure: CommandLineToolError?
    var createFailure: CommandLineToolError?
    @MainActor var holdsDownloads = false

    func hardwareProfiles(with tools: EmulatorToolchain) async -> Result<[EmulatorHardwareProfile], CommandLineToolError> {
        java = tools.javaHome
        return catalogFailure.map { .failure($0) } ?? .success([.init(id: "pixel_7", name: "Pixel 7")])
    }

    func systemImages(
        includingDownloads: Bool, with tools: EmulatorToolchain
    ) async -> Result<[EmulatorSystemImage], CommandLineToolError> {
        while includingDownloads, await holdsDownloads { try? await Task.sleep(for: .milliseconds(1)) }
        if includingDownloads, let downloadsFailure { return .failure(downloadsFailure) }
        let images = [("old", "35", true), ("new", "37.2", false)].map { id, level, installed in
            EmulatorSystemImage(
                id: id, apiLevel: level, tag: "google_apis", abi: EmulatorImageSelection.hostABI,
                description: "Phone", installed: installed
            )
        }
        return .success(includingDownloads ? images : [images[0]])
    }

    func installSystemImageAcceptingLicenses(
        _ id: String, with tools: EmulatorToolchain
    ) async -> Result<Void, CommandLineToolError> {
        changes.append(.install(id))
        return installFailure.map { .failure($0) } ?? .success(())
    }

    func createEmulator(
        _ request: EmulatorCreationRequest, with tools: EmulatorToolchain
    ) async -> Result<Void, CommandLineToolError> {
        changes.append(.create(request))
        return createFailure.map { .failure($0) } ?? .success(())
    }
}
