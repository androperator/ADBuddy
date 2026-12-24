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

    func testPhoneAndCreationRefusalsNeverMentionClearing() {
        let stale = EmulatorLeaseHolder(purpose: "tests", owner: nil, expiresAt: nil, isStale: true)
        var phone = EmulatorHelperErrorDetails(holder: stale)
        phone.phone = "serial"
        XCTAssertEqual(EmulatorLeaseMessage.text(code: "LEASE_HELD", details: phone), "This phone was left leased by “tests”.")
        for code in ["LEASE_HELD", "LEASE_RESERVED", "LEASE_CONFLICTING_RECORDS", "LEASE_NOT_GONE"] {
            let text = EmulatorLeaseMessage.text(code: code, details: .init(avd: "New", recover: true, holder: stale))
            XCTAssertEqual(text?.contains("Clear"), false, code)
        }
    }

    func testAFailedQueryNamesTheEmulatorAndKeepsTheCause() {
        var details = EmulatorHelperErrorDetails()
        XCTAssertNil(EmulatorLeaseMessage.text(code: "ADB_QUERY_FAILED", message: "adb: cannot bind", details: details))
        details.serial = "emulator-5556"
        let text = EmulatorLeaseMessage.text(code: "ADB_QUERY_FAILED", message: "console timed out", details: details)
        XCTAssertEqual(text, "emulator-5556 did not answer, so ADBuddy cannot tell which emulators are in use.\n\nconsole timed out")
    }

    func testAnUnfinishedCreationOrDeletionSaysSo() {
        var details = EmulatorHelperErrorDetails(recover: true)
        details.name = "Pixel"
        details.stderr = "Error: permission denied\n"
        let text = EmulatorLeaseMessage.text(code: "LEASE_NOT_GONE", details: details)
        XCTAssertEqual(text, "Creating or deleting Pixel did not finish cleanly, so its files may be incomplete.\n\nError: permission denied")
    }
}
