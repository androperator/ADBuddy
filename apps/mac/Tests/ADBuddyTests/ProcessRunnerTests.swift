import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

final class ProcessRunnerTests: XCTestCase {
    func testDrainsLargeStandardOutputWithoutBlocking() async {
        let result = await ProcessRunner().run(
            executablePath: "/bin/dd",
            arguments: ["if=/dev/zero", "bs=65536", "count=32"]
        )

        XCTAssertTrue(result.succeeded)
        XCTAssertEqual(result.standardOutput.count, 2_097_152)
    }

    func testPassesExplicitEnvironmentToManagedProcess() async {
        let result = await ProcessRunner().run(
            executablePath: "/usr/bin/printenv", arguments: ["ADBUDDY_TEST_VALUE"],
            environment: ["ADBUDDY_TEST_VALUE": "path with spaces"]
        )
        XCTAssertTrue(result.succeeded)
        XCTAssertEqual(String(decoding: result.standardOutput, as: UTF8.self), "path with spaces\n")
    }
}
