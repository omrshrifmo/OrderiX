// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "OrderixPos",
    platforms: [.iOS(.v15), .macOS(.v13)],
    products: [
        .library(name: "OrderixPos", targets: ["OrderixPos"]),
    ],
    targets: [
        .target(name: "OrderixPos", path: "Sources"),
    ]
)
