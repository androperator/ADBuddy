import Foundation
import XCTest
@testable import ADBuddyCore
@testable import ADBuddyMCP

@MainActor
final class ADBuddyMCPRecordingTests: XCTestCase {
    func testStartsWithTheOptionsAndStopsWithEveryClip() async throws {
        let recorder = TestRecorder([.success(.init(clips: [
            .init(primaryFileURL: URL(fileURLWithPath: "/shots/a_01_framed.mp4"),
                  originalFileURL: URL(fileURLWithPath: "/shots/a_01.mp4")),
            .init(primaryFileURL: URL(fileURLWithPath: "/shots/a_02.mp4"), originalFileURL: nil),
        ], warning: "One clip has no frame."))])
        recorder.endsByItself = false
        let service = service(recorder)

        let started = try await answer(service.startScreenRecording(
            serial: "PHONE", bitRateMegabitsPerSecond: 12, resolutionPercentage: 50, showsTaps: true, lease: "abc"
        ))
        let id = try XCTUnwrap(started["recordingId"] as? String)
        XCTAssertEqual(started as NSDictionary, ["recordingId": id, "serial": "PHONE", "state": "recording"])
        let request = try XCTUnwrap(recorder.requests.first)
        XCTAssertEqual(request.serial, "PHONE")
        XCTAssertEqual(request.sdk.rootPath, "/SDK")
        XCTAssertEqual(request.options, .init(bitRateMegabitsPerSecond: 12, resolution: .fiftyPercent, showsTaps: true))
        XCTAssertEqual(request.lease, "abc")
        // An agent cannot go over somebody else's lease.
        XCTAssertEqual(request.access, .control)

        await expectFailure("already active") { try await self.start(service) }
        let stopped = try await answer(service.stopScreenRecording(recordingID: id))
        XCTAssertEqual(stopped as NSDictionary, [
            "recordingId": id, "mediaType": "video/mp4", "path": "/shots/a_01_framed.mp4",
            "originalPath": "/shots/a_01.mp4", "warning": "One clip has no frame.",
            "clips": [["path": "/shots/a_01_framed.mp4", "originalPath": "/shots/a_01.mp4"], ["path": "/shots/a_02.mp4"]],
        ])
        XCTAssertEqual(recorder.stopped, 1)
        await expectFailure("No active") { try await service.stopScreenRecording(recordingID: id) }
    }

    /// Its time limit was reached, or the device was unplugged.
    func testKeepsTheResultOfARecordingThatEndedByItself() async throws {
        let recorder = TestRecorder([TestRecorder.clips("a.mp4"), TestRecorder.clips("b.mp4")])
        let service = service(recorder)
        let first = try await answer(start(service))
        var second: [String: Any]?
        for _ in 0..<500 where second == nil {
            second = try? await answer(start(service))
            try await Task.sleep(for: .milliseconds(5))
        }
        for (started, path) in [(first, "/shots/a.mp4"), (try XCTUnwrap(second), "/shots/b.mp4")] {
            let id = try XCTUnwrap(started["recordingId"] as? String)
            let stopped = try await answer(service.stopScreenRecording(recordingID: id))
            XCTAssertEqual(stopped["path"] as? String, path)
        }
        XCTAssertEqual(recorder.stopped, 0)
    }

    func testAnotherRecordingNeedNotWaitForTheFrames() async throws {
        let recorder = TestRecorder([TestRecorder.clips("a.mp4"), TestRecorder.clips("b.mp4")])
        recorder.finishes = false
        let service = service(recorder)
        _ = try await start(service)
        try await wait { (try? await self.start(service)) != nil }
        recorder.finishes = true
    }

    func testAFailedStartSaysWhyAndAllowsAnother() async throws {
        let recorder = TestRecorder([
            .failure(.init(code: "LEASE_HELD", message: "PHONE is leased for tests.")), TestRecorder.clips("a.mp4"),
        ])
        let service = service(recorder)
        let refusal = await ADBuddyMCPServer(service: service).callTool(
            ["name": "start_screen_recording", "arguments": ["serial": "PHONE", "showsTaps": true]] as [String: Any]
        )
        XCTAssertEqual(refusal["structuredContent"] as? [String: String], [
            "code": "LEASE_HELD", "error": "PHONE is leased for tests.",
        ])
        _ = try await start(service)
    }

    func testTheEndOfTheServerWaitsForTheClipsButNotForTheFrames() async throws {
        let recorder = TestRecorder([TestRecorder.clips("a.mp4"), TestRecorder.clips("b.mp4")])
        recorder.endsByItself = false
        recorder.saves = false
        recorder.finishes = false
        let service = service(recorder)
        _ = try await start(service, "ONE")
        _ = try await start(service, "TWO")
        var hasEnded = false
        let ending = Task {
            await service.stopAllScreenRecordings()
            hasEnded = true
        }
        try await wait { recorder.stopped == 2 }
        try await Task.sleep(for: .milliseconds(50))
        XCTAssertFalse(hasEnded)
        recorder.saves = true
        await ending.value
        recorder.finishes = true
    }

    private func wait(until isDone: () async -> Bool) async throws {
        let end = ContinuousClock.now + .seconds(10)
        while await !isDone() {
            guard ContinuousClock.now < end else { throw XCTestError(.timeoutWhileWaiting) }
            try await Task.sleep(for: .milliseconds(5))
        }
    }

    private func start(_ service: ADBuddyMCPService, _ serial: String = "PHONE") async throws -> Data {
        try await service.startScreenRecording(
            serial: serial, bitRateMegabitsPerSecond: nil, resolutionPercentage: nil, showsTaps: false, lease: nil
        )
    }

    private func answer(_ data: Data) throws -> [String: Any] {
        try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func expectFailure(_ words: String, _ operation: () async throws -> Data) async {
        do {
            _ = try await operation()
            XCTFail("Expected: \(words)")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains(words), error.localizedDescription)
        }
    }

    private func service(_ recorder: TestRecorder) -> ADBuddyMCPService {
        ADBuddyMCPService(
            sdkLocator: AndroidSDKLocator(
                environment: ["ANDROID_HOME": "/SDK"],
                homeDirectoryPath: "/Users/example",
                pathExists: { $0 == "/SDK" },
                isExecutable: { $0 == "/SDK/platform-tools/adb" }
            ),
            deviceList: TestDeviceList([]),
            recorder: recorder,
            leases: EmulatorLeaseControl(root: nil) { _ in throw CancellationError() }
        )
    }
}
