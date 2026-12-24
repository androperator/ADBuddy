import Foundation
import XCTest
@testable import ADBuddyCore

final class ScreenRecordingTests: XCTestCase {
    func testParsesTheDisplaySizes() {
        let output = "Physical size: 1080x2410\nOverride size: 720x1600"
        XCTAssertEqual(AndroidDisplaySizeParser.parse(output), AndroidDisplaySize(width: 1080, height: 2410))
        XCTAssertEqual(AndroidDisplaySizeParser.parseOverride(output), AndroidDisplaySize(width: 720, height: 1600))
    }

    func testCopiedRecordingFeedbackIncludesClipboardDetail() {
        let recordingURL = URL(fileURLWithPath: "/tmp/Pixel-9-Pro.mp4")
        let feedback = ScreenRecordingFeedback.success(
            recordingURL,
            warning: nil,
            copiedToClipboard: true
        )

        XCTAssertEqual(feedback.title, "Recording Saved")
        XCTAssertEqual(feedback.detail, "Pixel-9-Pro.mp4 copied to the clipboard.")
    }

    /// Banners about successes are off at first, and that must not hide a warning.
    func testOnlyASuccessWithoutAWarningCanGoUnseen() {
        let url = URL(fileURLWithPath: "/tmp/a.mp4")
        XCTAssertFalse(ScreenRecordingFeedback.success(url, warning: nil, copiedToClipboard: true).needsAttention)
        XCTAssertTrue(ScreenRecordingFeedback.success(url, warning: "Taps.", copiedToClipboard: true).needsAttention)
        XCTAssertTrue(ScreenRecordingFeedback.failure("No picture.").needsAttention)
    }

    func testAMilestoneIsReachedOnceOrNever() async {
        let reached = Milestone()
        reached.reach()
        reached.giveUp()
        let missed = Milestone()
        missed.giveUp()
        missed.reach()
        let answers = await [reached.wait(), missed.wait(), Milestone().wait(atMost: .milliseconds(10))]
        XCTAssertEqual(answers, [true, false, false])
    }
}
