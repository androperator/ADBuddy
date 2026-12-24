// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "mac-media",
    platforms: [
        .macOS(.v14),
    ],
    products: [
        .library(
            name: "MediaFraming",
            targets: ["MediaFraming"]
        ),
        .executable(
            name: "adbuddy-media",
            targets: ["adbuddy-media"]
        ),
    ],
    targets: [
        .target(name: "MediaFraming"),
        .executableTarget(name: "adbuddy-media", dependencies: ["MediaFraming"]),
    ]
)
