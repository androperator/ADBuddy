import AppKit
import SwiftUI

@MainActor
final class AndroidAutoWindowController: NSObject, NSWindowDelegate {
    static let shared = AndroidAutoWindowController()
    private var window: NSWindow?

    func show(device: AndroidDevice, preferences: AppPreferences, deviceStore: DeviceStore, desktopHeadUnit: DesktopHeadUnitStore) {
        desktopHeadUnit.selectDevice(device.serial)
        if let window {
            window.makeKeyAndOrderFront(nil)
            return
        }
        let content = AndroidAutoConfigurationView()
            .environment(preferences)
            .environment(deviceStore)
            .environment(desktopHeadUnit)
            .frame(width: 600, height: 340)
            .onExitCommand { [weak self] in self?.window?.close() }
        let hosting = NSHostingView(rootView: content)
        let window = NSWindow(contentRect: .zero, styleMask: [.titled, .closable], backing: .buffered, defer: false)
        window.title = "Android Auto"
        window.isReleasedWhenClosed = false
        window.tabbingMode = .disallowed
        window.delegate = self
        window.contentView = hosting
        window.setContentSize(hosting.fittingSize)
        self.window = window
        if let parent = MainWindowController.shared.window, let screen = parent.screen {
            window.setFrameOrigin(EmulatorCreationWindowController.origin(
                for: window.frame.size, parentFrame: parent.frame, visibleFrame: screen.visibleFrame
            ))
        } else {
            window.center()
        }
        window.makeKeyAndOrderFront(nil)
    }

    func windowWillClose(_ notification: Notification) {
        window = nil
    }
}
