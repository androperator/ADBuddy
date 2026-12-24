import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

final class StreamingProcessRunnerTests: XCTestCase {
    func testDeliversMultipleStandardOutputChunksBeforeNormalTermination() async {
        let events = await Self.collectEvents(
            executablePath: "/bin/sh",
            arguments: ["-c", "printf first; sleep 1; printf second"]
        )

        let chunks = events.compactMap { event -> Data? in
            guard case .standardOutput(let data) = event else {
                return nil
            }
            return data
        }

        XCTAssertGreaterThanOrEqual(chunks.count, 2)
        XCTAssertEqual(String(decoding: chunks.joined(), as: UTF8.self), "firstsecond")
        XCTAssertEqual(events.last, .terminated(exitStatus: 0, standardError: Data()))
    }

    func testReportsLaunchFailureAndNonzeroTerminationSeparately() async {
        let launchFailureEvents = await Self.collectEvents(
            executablePath: "/not/a/real/executable",
            arguments: []
        )
        let exitFailureEvents = await Self.collectEvents(
            executablePath: "/bin/sh",
            arguments: ["-c", "printf failed >&2; exit 7"]
        )

        guard case .launchFailed = launchFailureEvents.last else {
            return XCTFail("Expected a launch failure")
        }
        XCTAssertEqual(
            exitFailureEvents.last,
            .terminated(exitStatus: 7, standardError: Data("failed".utf8))
        )
    }

    func testCancellingOneStreamTerminatesOnlyItsOwnedProcess() async throws {
        let runner = StreamingProcessRunner()
        let markerURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("adbuddy-stream-cancelled-\(UUID().uuidString)")
        defer {
            try? FileManager.default.removeItem(at: markerURL)
        }

        let cancelledStream = Task {
            for await _ in runner.stream(
                executablePath: "/bin/sh",
                arguments: [
                    "-c",
                    "printf ready; trap 'touch \"$1\"; exit 0' TERM; while :; do sleep 0.1; done",
                    "streaming-process",
                    markerURL.path,
                ]
            ) {}
        }
        async let unaffectedEvents = Self.collectEvents(
            executablePath: "/bin/sh",
            arguments: ["-c", "sleep 1; printf unaffected"]
        )

        try await Task.sleep(for: .milliseconds(150))
        cancelledStream.cancel()
        await cancelledStream.value

        try await waitForFile(at: markerURL)
        let completedUnaffectedEvents = await unaffectedEvents
        let unaffectedOutput = completedUnaffectedEvents.compactMap { event -> Data? in
            guard case .standardOutput(let data) = event else {
                return nil
            }
            return data
        }

        XCTAssertEqual(String(decoding: unaffectedOutput.joined(), as: UTF8.self), "unaffected")
        XCTAssertEqual(completedUnaffectedEvents.last, .terminated(exitStatus: 0, standardError: Data()))
    }

    func testDeliversChunksReadBeforeExitAheadOfTermination() async {
        // Holds each chunk between its read and its delivery until termination is reported.
        // A correct runner waits for the chunks instead, so the hold ends at the timeout.
        let terminationReported = DispatchSemaphore(value: 0)
        let runner = StreamingProcessRunner(didReadChunk: {
            _ = terminationReported.wait(timeout: .now() + 1)
        })
        var events: [StreamingProcessEvent] = []

        for await event in runner.stream(
            executablePath: "/bin/sh",
            arguments: ["-c", "printf output; printf error >&2; sleep 0.3; printf last; exit 3"]
        ) {
            events.append(event)
            if case .terminated = event {
                terminationReported.signal()
                terminationReported.signal()
            }
        }

        XCTAssertEqual(Self.standardOutput(in: events), "outputlast")
        XCTAssertEqual(events.last, .terminated(exitStatus: 3, standardError: Data("error".utf8)))
    }

    func testReportsExitWhileAChildProcessKeepsThePipesOpen() async {
        let clock = ContinuousClock()
        let start = clock.now
        let events = await Self.collectEvents(
            executablePath: "/bin/sh",
            arguments: ["-c", "sleep 10 & printf output; printf error >&2; exit 3"]
        )

        XCTAssertLessThan(clock.now - start, .seconds(8))
        XCTAssertEqual(Self.standardOutput(in: events), "output")
        XCTAssertEqual(events.last, .terminated(exitStatus: 3, standardError: Data("error".utf8)))
    }

    func testCancellationStopsTheProcessWhileAChildProcessKeepsThePipesOpen() async throws {
        let markerURL = FileManager.default.temporaryDirectory
            .appendingPathComponent("adbuddy-stream-cancelled-\(UUID().uuidString)")
        defer {
            try? FileManager.default.removeItem(at: markerURL)
        }
        let clock = ContinuousClock()
        let start = clock.now

        // Leaving the loop drops the stream, which cancels it once the trap is installed.
        for await event in StreamingProcessRunner().stream(
            executablePath: "/bin/sh",
            arguments: [
                "-c",
                "trap 'touch \"$1\"; exit 0' TERM; sleep 10 & printf ready; while :; do sleep 0.1; done",
                "streaming-process",
                markerURL.path,
            ]
        ) {
            XCTAssertEqual(event, .standardOutput(Data("ready".utf8)))
            break
        }

        try await waitForFile(at: markerURL)
        XCTAssertLessThan(clock.now - start, .seconds(8))
    }

    private static func standardOutput(in events: [StreamingProcessEvent]) -> String {
        let chunks = events.compactMap { event -> Data? in
            guard case .standardOutput(let data) = event else {
                return nil
            }
            return data
        }
        return String(decoding: chunks.joined(), as: UTF8.self)
    }

    private static func collectEvents(executablePath: String, arguments: [String]) async -> [StreamingProcessEvent] {
        var events: [StreamingProcessEvent] = []
        for await event in StreamingProcessRunner().stream(executablePath: executablePath, arguments: arguments) {
            events.append(event)
        }
        return events
    }

    private func waitForFile(at url: URL) async throws {
        for _ in 0..<40 {
            if FileManager.default.fileExists(atPath: url.path) {
                return
            }
            try await Task.sleep(for: .milliseconds(50))
        }
        XCTFail("The cancelled stream did not terminate its owned process")
    }
}
