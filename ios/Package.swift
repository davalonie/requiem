// swift-tools-version: 6.0

import PackageDescription

let package = Package(
    name: "Requiem",
    platforms: [
        .iOS(.v18)
    ],
    products: [
        .library(
            name: "Requiem",
            targets: ["Requiem"]
        )
    ],
    targets: [
        .target(
            name: "Requiem",
            path: "Sources/Requiem"
        )
    ]
)
