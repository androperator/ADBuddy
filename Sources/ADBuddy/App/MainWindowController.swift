import AppKit

@MainActor
final class MainWindowController {
    static let shared = MainWindowController()

    private(set) weak var window: NSWindow?

    private init() {}

    /// SwiftUI reuses one window for the main scene, so it stays registered after closing.
    func register(_ window: NSWindow) {
        self.window = window
    }

    /// Returns true when SwiftUI needs to open the main window.
    func prepareToPresent() -> Bool {
        guard let window, window.isVisible || window.isMiniaturized else {
            return true
        }

        if window.isMiniaturized {
            window.deminiaturize(nil)
        }
        window.makeKeyAndOrderFront(nil)
        return false
    }
}
