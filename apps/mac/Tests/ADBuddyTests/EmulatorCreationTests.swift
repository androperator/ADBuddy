import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

final class EmulatorCreationTests: XCTestCase {
    private let profile = EmulatorHardwareProfile(id: "tv_720p", name: "Television", manufacturer: "Google", tag: "android-tv")
    private let image = EmulatorSystemImage(id: "system-images;android-36;android-tv;arm64-v8a", platform: "android-36", apiLevel: 36, tag: "android-tv", abi: "arm64-v8a", description: "TV", installed: true)

    @MainActor
    func testMissingNodeShowsSetupAndRetryClearsStaleGuidance() async {
        let store = EmulatorCreationStore(makeService: { _, _ in
            throw EmulatorCreationError("Node missing", kind: .nodeRuntime)
        })
        let configuration = EmulatorHelperConfiguration(helperPath: "", nodePath: "", javaHome: "")
        await store.load(configuration: configuration,
                         sdk: AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/adb", source: .standardLocation))
        XCTAssertTrue(store.needsNodeRuntime)
        XCTAssertFalse(store.isReady)
        XCTAssertFalse(store.isBusy)
        await store.load(configuration: configuration, sdk: nil)
        XCTAssertFalse(store.needsNodeRuntime)
        XCTAssertNotNil(store.errorMessage)
    }

    func testOldNodeIsClassifiedAsRuntimeSetupFailure() async {
        let service = EmulatorCreationService(invocation: .init(node: "/node", script: "/helper", environment: [:])) { _, _, _ in
            ProcessResult(standardOutput: Data("v22.0.0".utf8), standardError: Data(), exitStatus: 0,
                          durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
        }
        do {
            _ = try await service.check()
            XCTFail("Old Node must require setup")
        } catch {
            XCTAssertEqual((error as? EmulatorCreationError)?.kind, .nodeRuntime)
        }
    }

    @MainActor
    func testMissingCommandLineToolsShowSetupAndRetryUsesVersionedTools() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let helper = root.appendingPathComponent("cli.js")
        try Data().write(to: helper)
        let sdk = AndroidSDK(rootPath: root.path, adbPath: "/adb", source: .standardLocation)
        let configuration = EmulatorHelperConfiguration(helperPath: helper.path, nodePath: "/bin/sh", javaHome: "")
        let responses = CatalogResponses()
        let store = EmulatorCreationStore { configuration, sdk in
            let invocation = try EmulatorHelperInvocation.resolve(configuration: configuration, sdk: sdk)
            return EmulatorCreationService(invocation: invocation) { _, arguments, environment in
                if arguments.last == "profiles" {
                    XCTAssertEqual(environment["AVDMANAGER_PATH"], root.appendingPathComponent("cmdline-tools/19.0/bin/avdmanager").path)
                    XCTAssertEqual(environment["SDKMANAGER_PATH"], root.appendingPathComponent("cmdline-tools/19.0/bin/sdkmanager").path)
                }
                return await responses.respond(arguments)
            }
        }
        await store.load(configuration: configuration, sdk: sdk)
        XCTAssertEqual(store.errorKind, .sdkCommandLineTools)
        XCTAssertTrue(store.errorMessage?.contains(root.path) == true)
        XCTAssertTrue(store.errorMessage?.contains("avdmanager") == true)
        XCTAssertTrue(store.errorMessage?.contains("sdkmanager") == true)
        XCTAssertFalse(store.isReady)

        for package in ["latest", "19.0", "9.0"] {
            let bin = root.appendingPathComponent("cmdline-tools/\(package)/bin")
            try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
            for tool in package == "latest" ? ["sdkmanager"] : ["sdkmanager", "avdmanager"] {
                let executable = bin.appendingPathComponent(tool)
                try Data().write(to: executable)
                try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: executable.path)
            }
        }
        await store.load(configuration: configuration, sdk: sdk)
        XCTAssertTrue(store.isReady)
        XCTAssertNil(store.errorKind)
        XCTAssertNil(store.errorMessage)
    }

    func testValidationPreventsReplacementAndInvalidCapacity() throws {
        let request = EmulatorCreationRequest(name: "TV_Dev", profile: profile, image: image, storageGB: 24)
        try request.validate(existingNames: [])
        XCTAssertThrowsError(try request.validate(existingNames: ["TV_Dev"]))
        for name in ["", "../escape", "--force", "has spaces", String(repeating: "a", count: 81)] {
            XCTAssertThrowsError(try EmulatorCreationRequest(name: name, profile: profile, image: image, storageGB: 24).validate(existingNames: []))
        }
        XCTAssertThrowsError(try EmulatorCreationRequest(name: "TV", profile: profile, image: image, storageGB: 0).validate(existingNames: []))
        XCTAssertEqual(request.arguments, ["create", "TV_Dev", "--profile", "tv_720p", "--image", image.id, "--storage-size", "24G"])
    }

    func testImageTitlesUseStablePackageTagsInsteadOfMalformedDescriptions() {
        let image = EmulatorSystemImage(id: "image", platform: "android-37.2", apiLevel: 37,
            tag: "google_apis_playstore_ps16k", abi: "arm64-v8a", description: "->", installed: true)
        XCTAssertEqual(image.title, "API 37.2 · Google Play · 16 KB pages")
    }

    func testBundledImageCatalogClassifiesDownloadsAfterCarriageReturnProgress() async throws {
        let output = "Installed packages:\r\n"
            + "system-images;android-37.2;google_apis_ps16k;arm64-v8a | 7 | Installed image | system-images/android-37.2\n"
            + "Fetching remote repository...\rAvailable Packages:\n"
            + "system-images;android-37.2;google_apis_ps16k;arm64-v8a | 8 | Updated image\n"
            + "system-images;android-37.2;google_apis_playstore;arm64-v8a  7  Downloadable image\n"
        let service = EmulatorCreationService(invocation: .init(
            node: "/node", script: "/helper", environment: ["SDKMANAGER_PATH": "/sdkmanager"], usesBundledHelper: true
        )) { executable, arguments, _ in
            XCTAssertEqual(executable, "/sdkmanager")
            XCTAssertTrue([["--list_installed"], ["--list"]].contains(arguments))
            return ProcessResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0,
                                 durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
        }
        let installed = try await service.images(includeDownloads: false)
        XCTAssertEqual(installed.map(\.description), ["Installed image"])
        XCTAssertEqual(installed.first?.apiLevel, 37)
        let all = try await service.images(includeDownloads: true)
        XCTAssertEqual(all.map(\.description), ["Downloadable image", "Installed image"])
        XCTAssertEqual(all.map(\.installed), [false, true])
    }

    func testExplicitHelperStillSuppliesItsImageCatalog() async throws {
        let service = EmulatorCreationService(invocation: .init(
            node: "/node", script: "/custom-helper", environment: ["SDKMANAGER_PATH": "/sdkmanager"]
        )) { executable, arguments, _ in
            XCTAssertEqual(executable, "/node")
            XCTAssertEqual(arguments, ["/custom-helper", "images"])
            let output = #"{"protocolVersion":1,"ok":true,"data":{"images":[]}}"#
            return ProcessResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0,
                                 durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
        }
        let images = try await service.images(includeDownloads: true)
        XCTAssertTrue(images.isEmpty)
    }

    func testHardwareTypesSeparateSDKProfiles() {
        let cases: [(String, String?, EmulatorHardwareType)] = [
            ("pixel_7", nil, .phone), ("pixel_tablet", nil, .tablet),
            ("Nexus 7 2013", nil, .tablet), ("pixel_c", nil, .tablet),
            ("pixel_9_pro_fold", nil, .foldable), ("tv_720p", "android-tv", .tv),
            ("automotive_1024p_landscape", "android-automotive-playstore", .automotive),
            ("wearos_large_round", "android-wear", .wearOS),
            ("desktop_medium", "android-desktop", .desktop),
            ("xr_headset_device", "android-xr", .xr), ("ai_glasses_device", "ai-glasses", .glasses),
            ("future_device", "future-tag", .other), ("resizable", nil, .other)
        ]
        for (id, tag, expected) in cases {
            XCTAssertEqual(EmulatorHardwareProfile(id: id, name: id, manufacturer: nil, tag: tag).hardwareType, expected, id)
        }
    }

    func testTabletImagesAreExcludedFromPhoneAndAutomotiveImagesStaySeparate() {
        let tabletImage = EmulatorSystemImage(id: "tablet", platform: "android-35", apiLevel: 35, tag: "google_apis", abi: "arm64-v8a", description: "Google APIs Tablet", installed: false)
        let carImage = EmulatorSystemImage(id: "car", platform: "android-35", apiLevel: 35, tag: "android-automotive", abi: "arm64-v8a", description: "Automotive", installed: false)
        let images = [tabletImage, carImage, image]
        let phone = EmulatorHardwareProfile(id: "pixel_7", name: "Pixel 7", manufacturer: nil, tag: nil)
        let tablet = EmulatorHardwareProfile(id: "pixel_tablet", name: "Pixel Tablet", manufacturer: nil, tag: nil)
        let car = EmulatorHardwareProfile(id: "automotive_1080p", name: "Automotive", manufacturer: nil, tag: "android-automotive")
        XCTAssertTrue(EmulatorImageSelection.images(images, for: phone, abi: "arm64-v8a").isEmpty)
        XCTAssertEqual(EmulatorImageSelection.images(images, for: tablet, abi: "arm64-v8a").map(\.id), ["tablet"])
        XCTAssertEqual(EmulatorImageSelection.images(images, for: car, abi: "arm64-v8a").map(\.id), ["car"])
    }

    func testFiltersArchitectureAndDeviceFamily() {
        let phone = EmulatorSystemImage(id: "phone", platform: "android-35", apiLevel: 35, tag: "google_apis_playstore", abi: "arm64-v8a", description: "Phone", installed: true)
        let intel = EmulatorSystemImage(id: "intel", platform: "android-36", apiLevel: 36, tag: "android-tv", abi: "x86_64", description: "TV", installed: true)
        XCTAssertEqual(EmulatorImageSelection.images([phone, intel, image], for: profile, abi: "arm64-v8a").map(\.id), [image.id])
        let pixel = EmulatorHardwareProfile(id: "pixel_7", name: "Pixel", manufacturer: nil, tag: nil)
        XCTAssertEqual(EmulatorImageSelection.images([phone, image], for: pixel, abi: "arm64-v8a").map(\.id), ["phone"])
    }

    func testEnvelopeRequiresProtocolAndProcessSuccess() throws {
        let good = result(#"{"protocolVersion":1,"ok":true,"data":{"name":"@androperator/emulator","version":"0.1.1","capabilities":[]}}"#)
        let value: EmulatorHelperVersion = try EmulatorHelperClient.decode(good)
        XCTAssertEqual(value.version, "0.1.1")
        for raw in [#"{"protocolVersion":2,"ok":true,"data":{}}"#, "noise", #"{"protocolVersion":1,"ok":false,"error":{"message":"Choose another name"}}"#] {
            XCTAssertThrowsError(try EmulatorHelperClient.decode(result(raw)) as EmulatorHelperVersion)
        }
        XCTAssertThrowsError(try EmulatorHelperClient.decode(result(String(decoding: good.standardOutput, as: UTF8.self), status: 1)) as EmulatorHelperVersion)
    }

    func testDeletionUsesExactNameAndRequiresConfirmedResult() async throws {
        let recorder = CreationInvocationRecorder()
        let service = EmulatorCreationService(invocation: .init(node: "/node", script: "/cli.js", environment: [:])) { executable, arguments, environment in
            await recorder.record(executable, arguments, environment)
            let output = #"{"protocolVersion":1,"ok":true,"data":{"avdName":"TV_Test","deleted":true}}"#
            return ProcessResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0, durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
        }
        try await service.delete(name: "TV_Test")
        let calls = await recorder.arguments
        XCTAssertEqual(calls, [["/cli.js", "delete", "TV_Test"]])
        do {
            try await service.delete(name: "Different_AVD")
            XCTFail("Deletion must confirm the selected name")
        } catch { XCTAssertTrue(error.localizedDescription.contains("did not confirm deletion")) }
    }

    func testChecksCapabilitiesAndVerifiesCreatedIdentity() async throws {
        let recorder = CreationInvocationRecorder()
        let invocation = EmulatorHelperInvocation(node: "/node", script: "/cli.js", environment: ["ANDROID_HOME": "/SDK"])
        let service = EmulatorCreationService(invocation: invocation) { executable, arguments, environment in
            await recorder.record(executable, arguments, environment)
            let output: String
            if arguments == ["--version"] { output = "v24.0.0" }
            else if arguments.last == "--version" { output = #"{"protocolVersion":1,"ok":true,"data":{"name":"@androperator/emulator","version":"0.1.1","capabilities":["catalog.profiles","catalog.images","lease"]}}"# }
            else { output = #"{"protocolVersion":1,"ok":true,"data":{"name":"TV_Dev","exists":true}}"# }
            return ProcessResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0, durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
        }
        _ = try await service.check()
        try await service.create(EmulatorCreationRequest(name: "TV_Dev", profile: profile, image: image, storageGB: 24))
        let calls = await recorder.arguments
        XCTAssertEqual(calls.last?.prefix(3), ["/cli.js", "create", "TV_Dev"])
        XCTAssertFalse(calls.flatMap { $0 }.contains("--replace"))
        XCTAssertFalse(calls.flatMap { $0 }.contains("--accept-licenses"))
        do {
            try await service.create(EmulatorCreationRequest(name: "Other", profile: profile, image: image, storageGB: 24))
            XCTFail("Expected mismatched creation result to fail")
        } catch { XCTAssertTrue(error.localizedDescription.contains("did not confirm")) }
    }

    func testResolvesBundledHelperAndExplicitOverridesWithoutTerminalPATH() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let repo = root.appendingPathComponent("adbuddy")
        let helper = root.appendingPathComponent("emulator")
        let node = root.appendingPathComponent("node")
        try FileManager.default.createDirectory(at: repo.appendingPathComponent(".git"), withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: helper.appendingPathComponent("dist"), withIntermediateDirectories: true)
        try Data().write(to: repo.appendingPathComponent("Package.swift"))
        try Data().write(to: helper.appendingPathComponent("dist/cli.js"))
        try Data().write(to: node)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: node.path)
        let sdk = AndroidSDK(rootPath: "/chosen-sdk", adbPath: "/chosen-sdk/platform-tools/adb", source: .standardLocation)
        let bundle = repo.appendingPathComponent("dist/ADBuddy.app")
        let bundledScript = bundle.appendingPathComponent("Contents/Resources/Emulator/package/dist/cli.js")
        try FileManager.default.createDirectory(at: bundledScript.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: bundledScript)
        let resolved = try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: "", nodePath: "", javaHome: "/chosen-java"), sdk: sdk, environment: ["PATH": root.path], bundleURL: bundle)
        XCTAssertEqual(resolved.script, bundledScript.resolvingSymlinksInPath().path)
        XCTAssertEqual(resolved.node, node.path)
        XCTAssertEqual(resolved.environment["JAVA_HOME"], "/chosen-java")
        XCTAssertEqual(resolved.environment["SDKMANAGER_PATH"], "/chosen-sdk/cmdline-tools/latest/bin/sdkmanager")
        XCTAssertEqual(resolved.environment["ANDROID_HOME"], "/chosen-sdk")
        let avdEnvironments: [([String: String], String?)] = [
            ([:], nil),
            (["ANDROID_USER_HOME": "/custom-android"], "/custom-android/avd"),
            (["ANDROID_USER_HOME": "/custom-android", "ANDROID_AVD_HOME": ""], "/custom-android/avd"),
            (["ANDROID_USER_HOME": "/custom-android", "ANDROID_AVD_HOME": "/explicit-avds"], "/explicit-avds")
        ]
        for (environment, expectedRoot) in avdEnvironments {
            let invocation = try EmulatorHelperInvocation.resolve(
                configuration: .init(helperPath: helper.path, nodePath: node.path, javaHome: ""),
                sdk: sdk, environment: environment
            )
            XCTAssertEqual(invocation.environment["ANDROID_AVD_HOME"], expectedRoot)
        }
        XCTAssertThrowsError(try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: "/missing-helper", nodePath: node.path, javaHome: ""), sdk: sdk, environment: [:], bundleURL: repo.appendingPathComponent("dist/ADBuddy.app")))
        XCTAssertThrowsError(try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: "", nodePath: "/missing-node", javaHome: ""), sdk: sdk, environment: ["PATH": root.path], bundleURL: bundle))
        try FileManager.default.removeItem(at: bundledScript)
        // An existing sibling and a PATH helper must never rescue a missing bundle.
        XCTAssertThrowsError(try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: "", nodePath: node.path, javaHome: ""), sdk: sdk, environment: ["PATH": helper.path], bundleURL: bundle))

    }

    func testExternalNodeDiscoveryAndInvalidOverrides() throws {
        let home = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: home) }
        let bundle = home.appendingPathComponent("ADBuddy.app")
        let script = bundle.appendingPathComponent("Contents/Resources/Emulator/package/dist/cli.js")
        try FileManager.default.createDirectory(at: script.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: script)
        let sdk = AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/adb", source: .standardLocation)
        func resolve(_ nodePath: String = "") throws -> EmulatorHelperInvocation {
            try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: "", nodePath: nodePath, javaHome: ""),
                sdk: sdk, environment: [:], bundleURL: bundle, home: home, standardNodeDirectories: [])
        }
        XCTAssertThrowsError(try resolve()) { error in
            XCTAssertTrue(error.localizedDescription.contains("Install Node"))
        }
        for version in ["v24.1.0", "v24.2.0"] {
            let node = home.appendingPathComponent(".nvm/versions/node/\(version)/bin/node")
            try FileManager.default.createDirectory(at: node.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data().write(to: node)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: node.path)
        }
        XCTAssertTrue(try resolve().node.hasSuffix("v24.2.0/bin/node"))
        let explicit = home.appendingPathComponent(".nvm/versions/node/v24.1.0/bin/node").path
        XCTAssertEqual(try resolve(explicit).node, explicit)
        XCTAssertThrowsError(try resolve(home.appendingPathComponent("missing-node").path))
    }

    func testPackagedRuntimeAndLocalOverrides() async throws {
        guard let path = ProcessInfo.processInfo.environment["ADBUDDY_EMULATOR_TEST_BUNDLE"],
              let nodePath = ProcessInfo.processInfo.environment["ADBUDDY_EMULATOR_TEST_NODE"] else {
            throw XCTSkip("Set ADBUDDY_EMULATOR_TEST_BUNDLE and ADBUDDY_EMULATOR_TEST_NODE to verify a packaged app")
        }
        let bundle = URL(fileURLWithPath: path)
        let sdk = AndroidSDK(rootPath: "/missing-sdk", adbPath: "/missing-sdk/adb", source: .standardLocation)
        let configuration = EmulatorHelperConfiguration(helperPath: "", nodePath: nodePath, javaHome: "")
        let invocation = try EmulatorHelperInvocation.resolve(configuration: configuration, sdk: sdk,
            environment: ["PATH": "/usr/bin:/bin"], bundleURL: bundle)
        let version = try await EmulatorCreationService(invocation: invocation).check()
        struct Dependencies: Decodable {
            struct Component: Decodable { let version: String }
            let emulator: Component
        }
        let manifestURL = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("bundled-dependencies.json")
        let manifestData = try Data(contentsOf: manifestURL)
        let dependencies = try JSONDecoder().decode(Dependencies.self, from: manifestData)
        XCTAssertEqual(version.version, dependencies.emulator.version)
        XCTAssertEqual(try Data(contentsOf: bundle.appendingPathComponent("Contents/Resources/Emulator/bundled-dependencies.json")), manifestData)
        XCTAssertTrue(invocation.script.hasPrefix(bundle.path))
        XCTAssertEqual(invocation.node, nodePath)
        let macOSFiles = try FileManager.default.contentsOfDirectory(atPath: bundle.appendingPathComponent("Contents/MacOS").path)
        XCTAssertFalse(macOSFiles.contains { $0 == "node" || $0.hasPrefix("node-") })

        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let local = root.appendingPathComponent("local")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: bundle.appendingPathComponent("Contents/Resources/Emulator/package"), to: local)
        let override = try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: local.path, nodePath: nodePath, javaHome: ""), sdk: sdk,
            environment: ["PATH": "/usr/bin:/bin"], bundleURL: bundle)
        XCTAssertEqual(override.script, local.appendingPathComponent("dist/cli.js").resolvingSymlinksInPath().path)
        _ = try await EmulatorCreationService(invocation: override).check()
        XCTAssertThrowsError(try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: root.appendingPathComponent("absent").path, nodePath: nodePath, javaHome: ""), sdk: sdk, bundleURL: bundle))

        // Execute incompatible overrides with explicit external Node, without SDK calls.
        let incompatible = root.appendingPathComponent("incompatible.js")
        for response in [
            #"{"protocolVersion":2,"ok":true,"data":{"name":"@androperator/emulator","version":"9","capabilities":["catalog.profiles","catalog.images","lease"]}}"#,
            #"{"protocolVersion":1,"ok":true,"data":{"name":"@androperator/emulator","version":"0.1.1"}}"#,
            #"{"protocolVersion":1,"ok":true,"data":{"name":"other","version":"1","capabilities":["catalog.profiles","catalog.images","lease"]}}"#
        ] {
            try Data("console.log(\(String(reflecting: response)))".utf8).write(to: incompatible)
            let invalid = try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: incompatible.path, nodePath: nodePath, javaHome: ""), sdk: sdk, environment: ["PATH": "/usr/bin:/bin"], bundleURL: bundle)
            do {
                _ = try await EmulatorCreationService(invocation: invalid).check()
                XCTFail("Incompatible helper must fail")
            } catch { XCTAssertTrue(error is EmulatorCreationError) }
        }
    }

    func testRejectsOldNodeAndMissingCapabilities() async {
        for oldNode in [true, false] {
            let service = EmulatorCreationService(invocation: .init(node: "/node", script: "/helper", environment: [:])) { _, arguments, _ in
                let output = arguments == ["--version"] ? (oldNode ? "v22.0.0" : "v24.21.0") : #"{"protocolVersion":1,"ok":true,"data":{"name":"@androperator/emulator","version":"0.1.1"}}"#
                return ProcessResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0, durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
            }
            do {
                _ = try await service.check()
                XCTFail("Unsupported runtime or capabilities must fail")
            } catch {
                XCTAssertTrue(error.localizedDescription.contains(oldNode ? "Node" : "capabilities"))
            }
        }
    }

    @MainActor
    func testAutomaticCatalogFailurePreservesInstalledImagesAndCanRetry() async throws {
        let responses = CatalogResponses()
        let service = EmulatorCreationService(invocation: .init(node: "/node", script: "/cli.js", environment: [:])) { _, arguments, _ in
            await responses.respond(arguments)
        }
        let store = EmulatorCreationStore(makeService: { _, _ in service })
        await store.load(configuration: .init(helperPath: "", nodePath: "", javaHome: ""),
                         sdk: AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/adb", source: .standardLocation))
        XCTAssertEqual(store.images.map(\.id), ["installed"])
        XCTAssertEqual(store.imageID, "installed")
        XCTAssertNotNil(store.catalogError)
        XCTAssertNil(store.validationMessage(existingNames: []))
        XCTAssertFalse(store.isBusy)
        await store.loadDownloadableImages()
        XCTAssertNil(store.catalogError)
        XCTAssertEqual(store.images.map(\.id), ["installed", "download"])
        XCTAssertEqual(store.imageID, "installed")
        let attempts = await responses.catalogAttempts
        XCTAssertEqual(attempts, 2)
    }

    @MainActor
    func testInstalledOptionsRemainUsableWhileRemoteCatalogLoads() async throws {
        let catalogStarted = expectation(description: "Remote catalog requested")
        let gate = CatalogGate()
        let responses = CatalogResponses()
        let service = EmulatorCreationService(invocation: .init(node: "/node", script: "/cli.js", environment: [:])) { _, arguments, _ in
            if arguments.last == "images" {
                catalogStarted.fulfill()
                await gate.wait()
            }
            return await responses.respond(arguments)
        }
        let store = EmulatorCreationStore(makeService: { _, _ in service })
        let loading = Task {
            await store.load(configuration: .init(helperPath: "", nodePath: "", javaHome: ""),
                             sdk: AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/adb", source: .standardLocation))
        }
        await fulfillment(of: [catalogStarted], timeout: 3)
        XCTAssertTrue(store.isReady)
        XCTAssertTrue(store.isLoadingCatalog)
        XCTAssertFalse(store.isBusy)
        XCTAssertEqual(store.imageID, "installed")
        XCTAssertNil(store.validationMessage(existingNames: []))
        store.name = "My_Emulator"
        await gate.release()
        await loading.value
        XCTAssertEqual(store.name, "My_Emulator")
        XCTAssertFalse(store.isLoadingCatalog)
        XCTAssertFalse(store.isBusy)
    }

    @MainActor
    func testSuggestedNameTracksImageAndPreservesCustomName() async {
        let responses = CatalogResponses()
        let service = EmulatorCreationService(invocation: .init(node: "/node", script: "/cli.js", environment: [:])) { _, arguments, _ in
            await responses.respond(arguments)
        }
        let store = EmulatorCreationStore(makeService: { _, _ in service })
        await store.load(configuration: .init(helperPath: "", nodePath: "", javaHome: ""),
                         sdk: AndroidSDK(rootPath: "/sdk", adbPath: "/sdk/adb", source: .standardLocation))
        XCTAssertEqual(store.name, "Pixel_7_API_35")
        await store.loadDownloadableImages()
        store.imageID = "download"
        store.updateSuggestedName()
        XCTAssertEqual(store.name, "Pixel_7_API_37.2")
        store.name = "My_Test_Device"
        store.imageID = "installed"
        store.selectProfile()
        XCTAssertEqual(store.name, "My_Test_Device")
        store.name = ""
        store.updateSuggestedName()
        XCTAssertEqual(store.name, "Pixel_7_API_35")
    }

    private func result(_ text: String, status: Int32 = 0) -> ProcessResult {
        ProcessResult(standardOutput: Data(text.utf8), standardError: Data(), exitStatus: status, durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
    }
}

private actor CreationInvocationRecorder {
    var arguments: [[String]] = []
    func record(_ executable: String, _ arguments: [String], _ environment: [String: String]) {
        self.arguments.append(arguments)
    }
}

private actor CatalogResponses {
    var catalogAttempts = 0
    func respond(_ arguments: [String]) -> ProcessResult {
        let output: String
        if arguments == ["--version"] { output = "v24.0.0" }
        else if arguments.last == "--version" {
            output = #"{"protocolVersion":1,"ok":true,"data":{"name":"@androperator/emulator","version":"0.1.1","capabilities":["catalog.profiles","catalog.images","lease"]}}"#
        } else if arguments.last == "profiles" {
            output = #"{"protocolVersion":1,"ok":true,"data":{"profiles":[{"id":"pixel_7","name":"Pixel 7"}]}}"#
        } else {
            let installed = arguments.last == "--installed"
            if !installed { catalogAttempts += 1 }
            if !installed && catalogAttempts == 1 {
                return ProcessResult(standardOutput: Data(), standardError: Data(), exitStatus: 1, durationMilliseconds: 0, failureDescription: "Offline", wasCancelled: false)
            }
            let id = installed ? "installed" : "download"
            output = """
            {"protocolVersion":1,"ok":true,"data":{"images":[{"id":"\(id)","platform":"android-\(installed ? "35" : "37.2")","apiLevel":35,"tag":"google_apis","abi":"\(EmulatorImageSelection.hostABI)","description":"Phone","installed":\(installed)}]}}
            """
        }
        return ProcessResult(standardOutput: Data(output.utf8), standardError: Data(), exitStatus: 0, durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
    }
}

private actor CatalogGate {
    private var continuation: CheckedContinuation<Void, Never>?
    private var released = false

    func wait() async {
        guard !released else { return }
        await withCheckedContinuation { continuation = $0 }
    }

    func release() {
        released = true
        continuation?.resume()
        continuation = nil
    }
}
