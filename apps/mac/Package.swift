// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "ADBuddy",
    platforms: [
        .macOS(.v14),
    ],
    products: [
        .executable(
            name: "ADBuddy",
            targets: ["ADBuddy"]
        ),
    ],
    dependencies: [
        .package(path: "../../helpers/mac-media"),
    ],
    targets: [
        .executableTarget(
            name: "ADBuddy",
            path: "Sources/ADBuddy"
        ),
        .testTarget(
            name: "ADBuddyTests",
            dependencies: [
                "ADBuddy",
                .product(name: "MediaFraming", package: "mac-media"),
            ],
            path: "Tests/ADBuddyTests"
        ),
    ]
)
