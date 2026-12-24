import Foundation
import XCTest
@testable import ADBuddyCore
@testable import ADBuddyMCP

final class ADBuddyMCPScreenshotTests: XCTestCase {
    func testAnswersWithEverySavedFile() async throws {
        let screenshots = TestScreenshots([
            .success(.init(
                primaryFileURL: URL(fileURLWithPath: "/shots/a_framed.png"),
                originalFileURL: URL(fileURLWithPath: "/shots/a.png"),
                fiftyPercentFileURL: URL(fileURLWithPath: "/shots/a_framed_50.png")
            )),
            .success(.init(primaryFileURL: URL(fileURLWithPath: "/shots/b.png"), originalFileURL: nil)),
        ])
        let service = service(screenshots)

        let all = try await answer(service.takeScreenshot(serial: "PHONE"))
        XCTAssertEqual(all, [
            "serial": "PHONE", "mediaType": "image/png", "path": "/shots/a_framed.png",
            "originalPath": "/shots/a.png", "fiftyPercentPath": "/shots/a_framed_50.png",
        ])
        let one = try await answer(service.takeScreenshot(serial: "PHONE"))
        XCTAssertEqual(one, ["serial": "PHONE", "mediaType": "image/png", "path": "/shots/b.png"])
        let requests = await screenshots.requests
        XCTAssertEqual(requests.map(\.serial), ["PHONE", "PHONE"])
        XCTAssertEqual(requests.map(\.sdkPath), ["/SDK", "/SDK"])
    }

    func testAFailureSaysWhatTheCommandSaid() async {
        let service = service(TestScreenshots([
            .failure(.init(code: "DEVICE_NOT_FOUND", message: "PHONE is not connected.")),
        ]))
        do {
            _ = try await service.takeScreenshot(serial: "PHONE")
            XCTFail("Expected a failure")
        } catch {
            XCTAssertEqual(error.localizedDescription, "PHONE is not connected.")
        }
    }

    private func answer(_ data: Data) throws -> [String: String] {
        try JSONDecoder().decode([String: String].self, from: data)
    }

    private func service(_ screenshots: TestScreenshots) -> ADBuddyMCPService {
        ADBuddyMCPService(
            sdkLocator: AndroidSDKLocator(
                environment: ["ANDROID_HOME": "/SDK"],
                homeDirectoryPath: "/Users/example",
                pathExists: { $0 == "/SDK" },
                isExecutable: { $0 == "/SDK/platform-tools/adb" }
            ),
            deviceList: TestDeviceList([]),
            screenshots: screenshots,
            leases: EmulatorLeaseControl(root: nil) { _ in throw CancellationError() }
        )
    }
}
