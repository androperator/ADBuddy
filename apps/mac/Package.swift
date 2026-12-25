// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "ADBuddy",
    platforms: [
        .macOS(.v14),
    ],
    products: [
        .library(
            name: "ADBuddyCore",
            targets: ["ADBuddyCore"]
        ),
        .executable(
            name: "ADBuddy",
            targets: ["ADBuddy"]
        ),
    ],
    dependencies: [
        .package(path: "../../helpers/mac-media"),
    ],
    targets: [
        .target(
            name: "ADBuddyCore",
            path: "Sources/ADBuddyCore"
        ),
        .executableTarget(
            name: "ADBuddy",
            dependencies: ["ADBuddyCore"],
            path: "Sources/ADBuddy"
        ),
        .testTarget(
            name: "ADBuddyTests",
            dependencies: [
                "ADBuddy", "ADBuddyCore",
                .product(name: "MediaFraming", package: "mac-media"),
            ],
            path: "Tests/ADBuddyTests"
        ),
    ]
)
