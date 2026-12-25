import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

final class DeviceSelectionTests: XCTestCase {
    private let one = AndroidDevice.emulator(avd: "One", transportID: "7")
    /// It has the serial of `one`.
    private let successor = AndroidDevice.emulator(avd: "Two", transportID: "8")
    private let phone = AndroidDevice.phone()

    func testStartsWithThePreferredDevice() {
        XCTAssertEqual(DeviceSelection.initial(preferred: phone.id, in: [one, phone]), phone.id)
        XCTAssertEqual(DeviceSelection.initial(preferred: nil, in: [one, phone]), one.id)
        XCTAssertEqual(DeviceSelection.initial(preferred: one.id, in: [phone, successor]), phone.id)
        XCTAssertNil(DeviceSelection.initial(preferred: one.id, in: []))
    }

    func testNothingElseTakesThePlaceOfADeviceThatLeft() {
        XCTAssertEqual(DeviceSelection.updated([one.id], preferred: one.id, in: [successor, phone]), [])
        XCTAssertEqual(DeviceSelection.updated([one.id], preferred: nil, in: [phone]), [])
        XCTAssertEqual(DeviceSelection.updated([one.id, phone.id], preferred: one.id, in: [successor, phone]), [phone.id])
    }

    func testThePreferredDeviceIsSelectedAgainOnceItIsBack() {
        XCTAssertEqual(DeviceSelection.updated([], preferred: one.id, in: [one, phone]), [one.id])
        XCTAssertEqual(DeviceSelection.updated([phone.id], preferred: one.id, in: [one, phone]), [phone.id])
    }
}
