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
