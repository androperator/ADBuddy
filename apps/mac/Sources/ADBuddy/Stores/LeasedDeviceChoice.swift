import AppKit

/// What to do about a device that somebody else has leased.
enum LeasedDeviceChoice {
    case viewOnly
    case continueAnyway
    case cancel

    @MainActor
    static func ask(about deviceName: String, reason: String, viewOnly: String, harm: String) -> Self {
        let alert = NSAlert()
        alert.messageText = "“\(deviceName)” May Be in Use"
        alert.informativeText = "\(reason)\n\n\(harm)"
        alert.addButton(withTitle: viewOnly)
        alert.addButton(withTitle: "Continue Anyway")
        alert.addButton(withTitle: "Cancel")
        NSApp.activate(ignoringOtherApps: true)
        return switch alert.runModal() {
        case .alertFirstButtonReturn: .viewOnly
        case .alertSecondButtonReturn: .continueAnyway
        default: .cancel
        }
    }
}
