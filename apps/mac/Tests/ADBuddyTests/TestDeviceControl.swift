import Foundation
@testable import ADBuddy
@testable import ADBuddyCore

/// Does nothing to any device. It notes what it was asked, and gives the answers of the test.
@MainActor
final class TestDeviceControl: DeviceControlling {
    private(set) var requests: [String] = []
    /// Which connection each request was for.
    private(set) var connections: [AndroidDevice.ID] = []
    var details: Result<AndroidDeviceDetails, CommandLineToolError> = .failure(.init(message: "No details."))
    var foreground: Result<AndroidForegroundApplication, CommandLineToolError> = .success(.init(packageID: "com.front"))
    /// By serial. Whoever continues despite the lease gets past `leaseHeld`.
    var failures: [String: CommandLineToolError] = [:]
    var installed: [String: InstalledPackage] = [:]
    /// Whether answers have to wait.
    var isHeld = false

    static let leaseHeld = CommandLineToolError(code: "LEASE_HELD", message: "It is leased.")

    private func answer<Value>(
        _ request: String, _ device: AndroidDevice, _ despiteLease: Bool, _ value: Value
    ) async -> Result<Value, CommandLineToolError> {
        requests.append("\(request) on \(device.serial)" + (despiteLease ? " despite lease" : ""))
        connections.append(device.id)
        while isHeld { try? await Task.sleep(for: .milliseconds(1)) }
        guard let failure = failures[device.serial], !(despiteLease && failure.isAboutLease) else { return .success(value) }
        return .failure(failure)
    }

    func details(of device: AndroidDevice, sdk: AndroidSDK) async -> Result<AndroidDeviceDetails, CommandLineToolError> {
        requests.append("details on \(device.serial)")
        connections.append(device.id)
        while isHeld { try? await Task.sleep(for: .milliseconds(1)) }
        return details
    }

    func foregroundApp(
        on device: AndroidDevice, sdk: AndroidSDK
    ) async -> Result<AndroidForegroundApplication, CommandLineToolError> {
        requests.append("foreground on \(device.serial)")
        connections.append(device.id)
        return foreground
    }

    func perform(
        _ action: AndroidAppAction, on app: AndroidForegroundApplication, device: AndroidDevice, sdk: AndroidSDK,
        despiteLease: Bool
    ) async -> Result<AndroidForegroundApplication, CommandLineToolError> {
        await answer("\(action) \(app.packageID)", device, despiteLease, app)
    }

    func open(
        _ link: AndroidDeepLink, on device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool
    ) async -> Result<Void, CommandLineToolError> {
        await answer("open \(link.uri) \(link.targetPackageID ?? "")", device, despiteLease, ())
    }

    func change(
        _ setting: AndroidDeviceSettingAction, on device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool
    ) async -> Result<Void, CommandLineToolError> {
        await answer("\(setting)", device, despiteLease, ())
    }

    func install(
        _ archive: AndroidPackageArchive, on device: AndroidDevice, sdk: AndroidSDK, opensApp: Bool, despiteLease: Bool
    ) async -> Result<InstalledPackage, CommandLineToolError> {
        await answer(
            "install \(archive.displayName)\(opensApp ? " and open" : "")", device, despiteLease,
            installed[device.serial] ?? .installed
        )
    }
}

/// Answers the lease question, and keeps what it was asked.
@MainActor
final class TestLeaseAnswers {
    private(set) var questions: [String] = []
    private var answers: [String: Bool]
    /// What happens while the question is open.
    var meanwhile: () -> Void = {}

    /// By the device's name.
    init(_ answers: [String: Bool]) {
        self.answers = answers
    }

    var question: LeaseQuestion {
        LeaseQuestion { name, reason in
            self.questions.append("\(name): \(reason)")
            self.meanwhile()
            return self.answers[name] ?? false
        }
    }
}
