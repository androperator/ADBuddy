import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

final class EmulatorCreationTests: XCTestCase {
    private let profile = EmulatorHardwareProfile(id: "tv_720p", name: "Television", manufacturer: "Google", tag: "android-tv")
    private let image = EmulatorSystemImage(id: "system-images;android-36;android-tv;arm64-v8a", apiLevel: "36", tag: "android-tv", abi: "arm64-v8a", description: "TV", installed: true)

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
}
