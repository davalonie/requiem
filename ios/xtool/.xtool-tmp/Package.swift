// swift-tools-version: 6.0
import PackageDescription
let package = Package(
    name: "Requiem-Builder",
    platforms: [
        .iOS("18.0"),
    ],
    dependencies: [
        .package(name: "RootPackage", path: "../.."),
    ],
    targets: [
        .executableTarget(
    name: "Requiem-App",
    dependencies: [
        .product(name: "Requiem", package: "RootPackage"),
    ],
    linkerSettings: [
    .unsafeFlags([
        "-Xlinker", "-rpath", "-Xlinker", "@executable_path/Frameworks",
    ]),
]
)
    ]
)
