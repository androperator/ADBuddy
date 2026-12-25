import Foundation
import OSLog

enum AppLogger {
    private static let subsystem = Bundle.main.bundleIdentifier ?? "com.androperator.adbuddy"

    static let lifecycle = Logger(subsystem: subsystem, category: "Lifecycle")
    static let androidSDK = Logger(subsystem: subsystem, category: "AndroidSDK")
    static let devices = Logger(subsystem: subsystem, category: "Devices")
    static let screenshot = Logger(subsystem: subsystem, category: "Screenshot")
    static let mirroring = Logger(subsystem: subsystem, category: "Mirroring")
    static let recording = Logger(subsystem: subsystem, category: "Recording")
    static let notifications = Logger(subsystem: subsystem, category: "Notifications")
    static let menuBar = Logger(subsystem: subsystem, category: "MenuBar")
    static let settings = Logger(subsystem: subsystem, category: "Settings")
    static let logcat = Logger(subsystem: subsystem, category: "Logcat")
    static let emulator = Logger(subsystem: subsystem, category: "Emulator")
    static let droidSim = Logger(subsystem: subsystem, category: "DroidSim")
    static let appActions = Logger(subsystem: subsystem, category: "AppActions")
    static let deepLinks = Logger(subsystem: subsystem, category: "DeepLinks")
    static let deviceSettings = Logger(subsystem: subsystem, category: "DeviceSettings")
    static let apkInstallation = Logger(subsystem: subsystem, category: "APKInstallation")
}
