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
        XCTAssertNil(DeviceSelection.initial(preferred: one.id, in: [phone, successor]), "Nobody asked for these")
        XCTAssertNil(DeviceSelection.initial(preferred: nil, in: []))
    }

    func testNothingElseTakesThePlaceOfADeviceThatLeft() {
        XCTAssertEqual(DeviceSelection.updated([one.id], in: [successor, phone]), [])
        XCTAssertEqual(DeviceSelection.updated([one.id, phone.id], in: [successor, phone]), [phone.id])
        XCTAssertEqual(DeviceSelection.updated([], in: [one, phone]), [])
    }

    func testOnlyAPhoneIsTheSameAfterItCameBack() {
        let again = AndroidDevice(
            serial: phone.serial, displayName: "Again", connectionState: .connected, kind: .physical, model: nil,
            product: nil, deviceCodeName: nil, transportID: "99"
        )
        XCTAssertEqual(DeviceSelection.current(phone, in: [one, again, phone]), phone)
        XCTAssertEqual(DeviceSelection.current(phone, in: [one, again]), again)
        XCTAssertNil(DeviceSelection.current(one, in: [successor, phone]))
        let address = AndroidDevice(
            serial: "localhost:5555", displayName: "One", connectionState: .connected, kind: .physical, model: nil,
            product: nil, deviceCodeName: nil, transportID: "3"
        )
        let next = AndroidDevice(
            serial: "localhost:5555", displayName: "Two", connectionState: .connected, kind: .physical, model: nil,
            product: nil, deviceCodeName: nil, transportID: "4"
        )
        XCTAssertNil(DeviceSelection.current(address, in: [next]))
        XCTAssertNil(DeviceSelection.current(nil, in: [phone]))
    }
}
