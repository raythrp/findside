// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "Findside",
    platforms: [.macOS("15.0")],
    products: [
        .executable(name: "FindsideApp", targets: ["Findside"]),
        .library(name: "FindsideCore", targets: ["FindsideCore"]),
    ],
    targets: [
        .target(name: "FindsideCore", path: "Sources/FindsideCore"),
        .executableTarget(
            name: "Findside",
            dependencies: ["FindsideCore"],
            path: "Sources/Findside",
            linkerSettings: [.linkedFramework("AVKit")]
        ),
        .testTarget(
            name: "FindsideCoreTests",
            dependencies: ["FindsideCore"],
            path: "Tests/FindsideCoreTests"
        ),
        .testTarget(
            name: "FindsideTests",
            dependencies: ["Findside", "FindsideCore"],
            path: "Tests/FindsideTests"
        ),
    ]
)
