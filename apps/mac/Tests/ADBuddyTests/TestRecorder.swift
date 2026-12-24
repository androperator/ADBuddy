import Foundation
@testable import ADBuddyCore

/// Records nothing. Each recording goes through its stages as the test says, and gives the next answer.
@MainActor
final class TestRecorder: ScreenRecording {
    private(set) var requests: [ScreenRecordingRequest] = []
    private(set) var stopped = 0
    private var results: [ScreenRecordingResult]
    /// Whether a recording ends without being stopped.
    var endsByItself = true
    /// Whether it says that its clips are safe.
    var saves = true
    /// Whether the frames are done.
    var finishes = true

    init(_ results: [ScreenRecordingResult]) {
        self.results = results
    }

    nonisolated static func clips(_ names: String..., warning: String? = nil) -> ScreenRecordingResult {
        .success(.init(clips: names.map {
            .init(primaryFileURL: URL(fileURLWithPath: "/shots/\($0)"), originalFileURL: nil)
        }, warning: warning))
    }

    func record(
        _ request: ScreenRecordingRequest,
        onStage: @escaping @MainActor @Sendable (ScreenRecordingStage) -> Void
    ) async -> ScreenRecordingResult {
        requests.append(request)
        let result = results.removeFirst()
        guard case .success = result else { return result }
        onStage(.started)
        while !endsByItself, !Task.isCancelled { await pause() }
        if Task.isCancelled { stopped += 1 }
        while !saves { await pause() }
        onStage(.saved(warning: try? result.get().warning))
        while !finishes { await pause() }
        return result
    }

    /// Goes on after a cancellation too, as the command does.
    private func pause() async {
        await Task { try? await Task.sleep(for: .milliseconds(1)) }.value
    }
}
