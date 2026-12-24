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
    ],
    targets: [
        .target(name: "MediaFraming"),
    ]
)
