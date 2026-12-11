// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "Mobl",
    platforms: [.iOS(.v15)],
    products: [.library(name: "Mobl", targets: ["Mobl"])],
    targets: [
        // Header-only module for the Rust exports; the app links the Rust staticlib.
        .systemLibrary(name: "MoblC", path: "Sources/MoblC"),
        .target(name: "Mobl", dependencies: ["MoblC"]),
    ]
)
