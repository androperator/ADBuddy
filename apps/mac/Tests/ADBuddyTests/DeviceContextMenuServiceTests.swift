import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class DeviceContextMenuServiceTests: XCTestCase {
    func testCopiesDeviceIdentifierAsPlainText() {
        let pasteboard = TestDeviceIdentifierPasteboard()
        let service = DeviceIdentifierClipboardService(pasteboard: pasteboard)

        service.copyDeviceIdentifier("emulator-5554")

        XCTAssertEqual(pasteboard.string, "emulator-5554")
    }
}

@MainActor
private final class TestDeviceIdentifierPasteboard: DeviceIdentifierPasteboardWriting {
    private(set) var string: String?

    func writeString(_ string: String) -> Bool {
        self.string = string
        return true
    }
}
