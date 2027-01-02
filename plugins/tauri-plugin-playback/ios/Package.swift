// swift-tools-version:5.5
import PackageDescription

let package = Package(
  name: "tauri-plugin-playback",
  platforms: [.iOS("16.4")],
  products: [
    .library(name: "tauri-plugin-playback", type: .static, targets: ["tauri-plugin-playback"])
  ],
  dependencies: [
    // The plugin's build script leaves it there.
    .package(name: "Tauri", path: "../.tauri/tauri-api")
  ],
  targets: [
    .target(name: "tauri-plugin-playback", dependencies: [.byName(name: "Tauri")], path: "Sources"),
    .testTarget(name: "PlayerTests", dependencies: ["tauri-plugin-playback"], path: "Tests"),
  ]
)
