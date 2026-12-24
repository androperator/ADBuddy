import XCTest
@testable import ADBuddyCore

final class EmulatorLeaseTests: XCTestCase {
    func testLabelsPutTheTimeBeforeTheTask() {
        let now = Date()
        let holder = EmulatorLeaseHolder(purpose: "tests", owner: "agent", expiresAt: now.addingTimeInterval(1))
        let time = holder.expiry(now: now)!
        for (lease, label) in [
            (EmulatorLease(state: .leased, holder: holder), "In use until \(time) by “tests” (agent)"),
            (.init(state: .leased), "In use by another task"),
            (.init(state: .stale, holder: holder, recoverable: true), "Left leased by “tests” (agent)"),
            (.init(state: .reserved), "Being started or changed"),
            (.init(state: .reserved, recoverable: true), "Blocked by an unfinished start or change"),
            (.init(state: .stopping, holder: holder), "Being stopped"),
            (.init(state: .stopping, holder: holder, recoverable: true), "Blocked by an unfinished stop"),
            (.init(state: .corrupt, recoverable: true, recordFiles: ["/a", "/b"]), "Blocked by several lease records"),
            (.init(state: .corrupt, recordFiles: ["/a"]), "Blocked by a damaged lease record"),
        ] {
            XCTAssertEqual(lease.label(now: now), label)
            XCTAssertEqual(lease.isUnderway, label.hasPrefix("Being"))
            XCTAssertEqual(lease.help(now: now), label + (label.contains("damaged") ? ":\n/a" : ""))
        }
    }

    func testHolderTextFromOtherProgramsIsOneShortPlainLine() {
        let holder = EmulatorLeaseHolder(purpose: "a\n\u{202E}b\t c" + String(repeating: "x", count: 200), owner: " \n", expiresAt: nil)
        XCTAssertEqual(holder.purpose?.hasPrefix("a b c"), true)
        XCTAssertEqual(holder.purpose?.count, 80)
        XCTAssertNil(holder.owner)
    }
}
