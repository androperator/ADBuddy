import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

final class LogcatWindowIDTests: XCTestCase {
    func testADeviceHasOneWindow() throws {
        let identity = LogcatWindowID(serial: "emulator-5554")

        XCTAssertEqual(identity, LogcatWindowID(serial: "emulator-5554"))
        XCTAssertNotEqual(identity, LogcatWindowID(serial: "device-1234"))

        // Emulators use the same serials again.
        let emulator = LogcatWindowID(serial: "emulator-5554", avd: "/avd/Pixel_9.avd")
        XCTAssertNotEqual(emulator, identity)
        XCTAssertNotEqual(emulator, LogcatWindowID(serial: "emulator-5554", avd: "/avd/Tablet.avd"))
        XCTAssertEqual(try JSONDecoder().decode(LogcatWindowID.self, from: JSONEncoder().encode(emulator)), emulator)

        let encodedIdentity = try JSONEncoder().encode(identity)
        XCTAssertEqual(try JSONDecoder().decode(LogcatWindowID.self, from: encodedIdentity), identity)
    }
}
