import Foundation
import XCTest
@testable import ADBuddy

final class NodeLocatorTests: XCTestCase {
    private var home: URL!

    override func setUpWithError() throws {
        home = FileManager.default.temporaryDirectory.appendingPathComponent("ADBuddyNode-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: home)
    }

    private func install(_ path: String) throws -> String {
        let node = home.appendingPathComponent(path)
        try FileManager.default.createDirectory(at: node.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data().write(to: node)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: node.path)
        return node.path
    }

    private func find(_ path: String = "", searching directory: String? = nil) throws -> String {
        try NodeLocator.node(
            at: path, environment: directory.map { ["PATH": "/missing:\($0)"] } ?? [:], home: home, standardDirectories: []
        )
    }

    func testFindsTheNewestNodeOfNvmAndPrefersThePath() throws {
        XCTAssertThrowsError(try find()) { XCTAssertTrue($0.localizedDescription.contains("Install it")) }
        let old = try install(".nvm/versions/node/v9.9.0/bin/node")
        let new = try install(".nvm/versions/node/v24.10.0/bin/node")
        _ = try install(".nvm/versions/node/v24.9.0/bin/node")
        // The test's folder may be reached through a link.
        XCTAssertTrue(try find().hasSuffix("/v24.10.0/bin/node"))
        XCTAssertNotEqual(old, new)
        let onPath = try install("tools/node")
        XCTAssertEqual(try find(searching: home.appendingPathComponent("tools").path), onPath)
    }

    func testAChosenNodeIsUsedOrReported() throws {
        _ = try install(".volta/bin/node")
        let chosen = try install("my node/node")
        XCTAssertEqual(try find(" \(chosen)\n"), chosen)
        XCTAssertThrowsError(try find("/missing/node")) { XCTAssertTrue($0.localizedDescription.contains("executable path")) }
    }
}
