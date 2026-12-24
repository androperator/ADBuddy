import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

final class EmulatorCreationTests: XCTestCase {
    private let profile = EmulatorHardwareProfile(id: "tv_720p", name: "Television", manufacturer: "Google", tag: "android-tv")
    private let image = EmulatorSystemImage(id: "system-images;android-36;android-tv;arm64-v8a", apiLevel: "36", tag: "android-tv", abi: "arm64-v8a", description: "TV", installed: true)

    func testOldNodeIsClassifiedAsRuntimeSetupFailure() async {
        let service = DesktopHeadUnitService(invocation: .init(node: "/node", script: "/helper", environment: [:])) { _, _, _ in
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

    func testValidationPreventsReplacementAndInvalidCapacity() throws {
        func request(_ name: String, storageGB: Int = 24) -> EmulatorCreationRequest {
            .init(name: name, profileID: profile.id, imageID: image.id, storageGB: storageGB)
        }
        try request("TV_Dev").validate(existingNames: [])
        XCTAssertThrowsError(try request("TV_Dev").validate(existingNames: ["TV_Dev"]))
        for name in ["", "../escape", "--force", "has spaces", String(repeating: "a", count: 81)] {
            XCTAssertThrowsError(try request(name).validate(existingNames: []))
        }
        XCTAssertThrowsError(try request("TV", storageGB: 0).validate(existingNames: []))
    }

    func testInstalledAndNewerImagesComeFirst() {
        func image(_ platform: String, _ level: String, installed: Bool = false) -> EmulatorSystemImage {
            .init(id: "system-images;android-\(platform);android-tv;arm64-v8a", apiLevel: level, tag: "android-tv",
                  abi: "arm64-v8a", description: "TV", installed: installed)
        }
        let images = [
            image("Baklava", "Baklava"), image("9", "9"), image("35", "35"), image("36", "36"), image("36.1", "36.1"),
            image("35-ext15", "35"), image("30", "30", installed: true),
        ]
        XCTAssertEqual(
            EmulatorImageSelection.images(images.shuffled(), for: profile, abi: "arm64-v8a").map(\.platform),
            ["30", "36.1", "36", "35", "35-ext15", "9", "Baklava"]
        )
    }

    func testImageTitlesUseStablePackageTagsInsteadOfMalformedDescriptions() {
        for (platform, level) in [("37.2", "37.2"), ("35-ext15", "35"), ("Baklava", "Baklava")] {
            let image = EmulatorSystemImage(
                id: "system-images;android-\(platform);google_apis_playstore_ps16k;arm64-v8a", apiLevel: level,
                tag: "google_apis_playstore_ps16k", abi: "arm64-v8a", description: "->", installed: true
            )
            XCTAssertEqual(image.title, "API \(platform) · Google Play · 16 KB pages")
        }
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
        let tabletImage = EmulatorSystemImage(id: "tablet", apiLevel: "35", tag: "google_apis", abi: "arm64-v8a", description: "Google APIs Tablet", installed: false)
        let carImage = EmulatorSystemImage(id: "car", apiLevel: "35", tag: "android-automotive", abi: "arm64-v8a", description: "Automotive", installed: false)
        let images = [tabletImage, carImage, image]
        let phone = EmulatorHardwareProfile(id: "pixel_7", name: "Pixel 7", manufacturer: nil, tag: nil)
        let tablet = EmulatorHardwareProfile(id: "pixel_tablet", name: "Pixel Tablet", manufacturer: nil, tag: nil)
        let car = EmulatorHardwareProfile(id: "automotive_1080p", name: "Automotive", manufacturer: nil, tag: "android-automotive")
        XCTAssertTrue(EmulatorImageSelection.images(images, for: phone, abi: "arm64-v8a").isEmpty)
        XCTAssertEqual(EmulatorImageSelection.images(images, for: tablet, abi: "arm64-v8a").map(\.id), ["tablet"])
        XCTAssertEqual(EmulatorImageSelection.images(images, for: car, abi: "arm64-v8a").map(\.id), ["car"])
    }

    func testFiltersArchitectureAndDeviceFamily() {
        let phone = EmulatorSystemImage(id: "phone", apiLevel: "35", tag: "google_apis_playstore", abi: "arm64-v8a", description: "Phone", installed: true)
        let intel = EmulatorSystemImage(id: "intel", apiLevel: "36", tag: "android-tv", abi: "x86_64", description: "TV", installed: true)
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
        let version = try await DesktopHeadUnitService(invocation: invocation).check()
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
        _ = try await DesktopHeadUnitService(invocation: override).check()
        XCTAssertThrowsError(try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: root.appendingPathComponent("absent").path, nodePath: nodePath, javaHome: ""), sdk: sdk, bundleURL: bundle))

        // Execute incompatible overrides with explicit external Node, without SDK calls.
        let incompatible = root.appendingPathComponent("incompatible.js")
        for response in [
            #"{"protocolVersion":2,"ok":true,"data":{"name":"@androperator/emulator","version":"9","capabilities":["dhu","lease"]}}"#,
            #"{"protocolVersion":1,"ok":true,"data":{"name":"@androperator/emulator","version":"0.1.1"}}"#,
            #"{"protocolVersion":1,"ok":true,"data":{"name":"other","version":"1","capabilities":["dhu","lease"]}}"#
        ] {
            try Data("console.log(\(String(reflecting: response)))".utf8).write(to: incompatible)
            let invalid = try EmulatorHelperInvocation.resolve(configuration: .init(helperPath: incompatible.path, nodePath: nodePath, javaHome: ""), sdk: sdk, environment: ["PATH": "/usr/bin:/bin"], bundleURL: bundle)
            do {
                _ = try await DesktopHeadUnitService(invocation: invalid).check()
                XCTFail("Incompatible helper must fail")
            } catch { XCTAssertTrue(error is EmulatorCreationError) }
        }
    }

    func testRejectsOldNodeAndMissingCapabilities() async {
        for oldNode in [true, false] {
            let service = DesktopHeadUnitService(invocation: .init(node: "/node", script: "/helper", environment: [:])) { _, arguments, _ in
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

    private func result(_ text: String, status: Int32 = 0) -> ProcessResult {
        ProcessResult(standardOutput: Data(text.utf8), standardError: Data(), exitStatus: status, durationMilliseconds: 0, failureDescription: nil, wasCancelled: false)
    }
}
