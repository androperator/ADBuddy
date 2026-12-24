import XCTest
@testable import ADBuddyCore

final class AndroidDeepLinkTests: XCTestCase {
    func testRejectsIncompleteAndWhitespaceContainingURIs() {
        XCTAssertNil(AndroidDeepLink(uri: ""))
        XCTAssertNil(AndroidDeepLink(uri: "https://"))
        XCTAssertNil(AndroidDeepLink(uri: "https://example.com/with spaces"))
        XCTAssertNil(AndroidDeepLink(uri: "https://example.com", targetPackageID: "com.example app"))
    }
}
