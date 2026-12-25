import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

final class LogcatEntryTextFormatterTests: XCTestCase {
    func testFormatsSelectedEntriesAsReadableText() {
        let midnight = Calendar.current.startOfDay(for: .now)
        let entry = LogcatEntry(
            id: 1,
            timestamp: midnight,
            priority: .warn,
            processID: 101,
            threadID: 201,
            tag: "Network",
            message: "Retrying connection"
        )

        XCTAssertEqual(
            LogcatEntryTextFormatter.string(from: entry),
            "00:00:00.000 W Network (PID 101, TID 201): Retrying connection"
        )
        XCTAssertEqual(LogcatEntryTextFormatter.string(from: .init(gap: "Something is missing.")), "--- Something is missing.")
    }
}
