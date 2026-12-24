import ADBuddyCore
import AppKit

/// What to do about a device that somebody else has leased.
enum LeasedDeviceChoice {
    case viewOnly
    case continueAnyway
    case cancel

    @MainActor
    static func ask(about deviceName: String, reason: String, viewOnly: String? = nil, harm: String) -> Self {
        let alert = NSAlert()
        alert.messageText = "“\(deviceName)” May Be in Use"
        alert.informativeText = "\(reason)\n\n\(harm)"
        // Return presses the first one, unless that is Cancel, which has Escape. Neither key disturbs anybody.
        let buttons: [(String, Self)] = if let viewOnly {
            [(viewOnly, .viewOnly), ("Continue Anyway", .continueAnyway), ("Cancel", .cancel)]
        } else {
            [("Cancel", .cancel), ("Continue Anyway", .continueAnyway)]
        }
        for (title, _) in buttons { alert.addButton(withTitle: title) }
        NSApp.activate(ignoringOtherApps: true)
        let index = alert.runModal().rawValue - NSApplication.ModalResponse.alertFirstButtonReturn.rawValue
        return buttons.indices.contains(index) ? buttons[index].1 : .cancel
    }
}

/// Asks the person whether to go on with a device that somebody else may be using.
@MainActor
struct LeaseQuestion {
    /// Lists the devices once more, as the question can be open for long.
    var deviceList: any DeviceListing = CommandLineTool()
    /// The device's name, and why it was refused.
    let continues: (String, String) -> Bool

    /// Nil if the person chose not to disturb whoever has the device.
    ///
    /// The answer is only about this device.
    func asking<Value>(
        about device: AndroidDevice,
        sdk: AndroidSDK,
        while isWanted: () -> Bool = { true },
        _ action: @MainActor (_ despiteLease: Bool) async -> Result<Value, CommandLineToolError>
    ) async -> Result<Value, CommandLineToolError>? {
        let result = await action(false)
        guard case let .failure(error) = result, error.isAboutLease, !Task.isCancelled, isWanted() else { return result }
        guard continues(device.displayName, error.message) else { return nil }
        if let problem = await deviceList.problem(with: device, sdk: sdk) { return .failure(problem) }
        return isWanted() && !Task.isCancelled ? await action(true) : result
    }
}

extension LeaseQuestion {
    init(harm: String) {
        self.init { deviceName, reason in
            LeasedDeviceChoice.ask(about: deviceName, reason: reason, harm: harm) == .continueAnyway
        }
    }
}
