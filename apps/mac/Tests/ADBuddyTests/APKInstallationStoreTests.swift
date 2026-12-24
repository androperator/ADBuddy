import Foundation
import XCTest
@testable import ADBuddy
@testable import ADBuddyCore

@MainActor
final class APKInstallationStoreTests: XCTestCase {
    private let archive = AndroidPackageArchive(fileURL: URL(fileURLWithPath: "/apps/example.apk"))
    private let sdk = AndroidSDK(rootPath: "/SDK", adbPath: "/SDK/platform-tools/adb", source: .androidHome)

    func testInstallsOnEverySelectedDeviceAndKeepsEachResult() async {
        let control = TestDeviceControl()
        control.installed = ["two": .opened, "three": .notOpened("Installed, but not opened.")]
        control.failures = ["four": .init(code: "INSTALL_FAILED", message: "four refused the app.")]
        let store = APKInstallationStore(backend: control, leaseQuestion: TestLeaseAnswers([:]).question)
        let devices = ["one", "two", "three", "four"].map { AndroidDevice.phone(serial: $0, name: $0) }

        store.presentInstaller(for: archive.fileURL)
        XCTAssertTrue(store.isPresentingInstaller)
        control.isHeld = true
        store.install(archive: archive, on: devices, sdk: sdk, openAfterInstall: true)
        await wait(for: "all to begin") { control.requests.count == 4 }
        XCTAssertEqual(store.deviceStates["one"], .installing)
        // Neither another file nor another start can come between.
        store.install(archive: archive, on: devices, sdk: sdk, openAfterInstall: true)
        store.dismissInstaller()
        XCTAssertTrue(store.isPresentingInstaller)
        control.isHeld = false
        await wait(for: "the end") { !store.isInstalling }

        XCTAssertEqual(control.requests.sorted(), ["four", "one", "three", "two"].map { "install example.apk and open on \($0)" })
        XCTAssertEqual(store.deviceStates, [
            "one": .succeeded(.installed), "two": .succeeded(.opened),
            "three": .succeeded(.notOpened("Installed, but not opened.")), "four": .failed("four refused the app."),
        ])
        XCTAssertEqual(store.installationDevices, devices)
        XCTAssertEqual(store.feedback, APKInstallationFeedback(
            isSuccess: false, title: "APK Installation Finished", detail: "example.apk installed on 3 of 4 devices."
        ))
    }

    func testAsksAboutEachLeasedDevice() async {
        let control = TestDeviceControl()
        control.failures = ["one": TestDeviceControl.leaseHeld, "two": TestDeviceControl.leaseHeld]
        let devices = ["one", "two", "three"].map { AndroidDevice.phone(serial: $0, name: $0) }
        let answers = TestLeaseAnswers(["one": true, "two": false], devices: devices)
        let store = APKInstallationStore(backend: control, leaseQuestion: answers.question)

        store.presentInstaller(for: archive.fileURL)
        store.install(archive: archive, on: devices, sdk: sdk, openAfterInstall: false)
        await wait(for: "the end") { !store.isInstalling }

        XCTAssertEqual(answers.questions.sorted(), ["one: It is leased.", "two: It is leased."])
        XCTAssertEqual(control.requests.filter { $0.hasSuffix("despite lease") }, ["install example.apk on one despite lease"])
        XCTAssertEqual(store.deviceStates, [
            "one": .succeeded(.installed), "two": .failed("Not installed, because the device may be in use."),
            "three": .succeeded(.installed),
        ])
    }

    private func wait(for what: String, until isDone: () -> Bool) async {
        for _ in 0..<500 where !isDone() { try? await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(isDone(), "Timed out waiting for \(what)")
    }
}
