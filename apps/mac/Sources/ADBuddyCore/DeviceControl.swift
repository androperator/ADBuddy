import Foundation

/// What the app asks a connected device to tell or to do. `despiteLease` is only for after the
/// person at this Mac was asked, as somebody else may be using the device.
public protocol DeviceControlling: Sendable {
    func details(of device: AndroidDevice, sdk: AndroidSDK) async -> Result<AndroidDeviceDetails, CommandLineToolError>

    func foregroundApp(
        on device: AndroidDevice, sdk: AndroidSDK
    ) async -> Result<AndroidForegroundApplication, CommandLineToolError>

    func perform(
        _ action: AndroidAppAction, on app: AndroidForegroundApplication, device: AndroidDevice, sdk: AndroidSDK,
        despiteLease: Bool
    ) async -> Result<AndroidForegroundApplication, CommandLineToolError>

    func open(
        _ link: AndroidDeepLink, on device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool
    ) async -> Result<Void, CommandLineToolError>

    func change(
        _ setting: AndroidDeviceSettingAction, on device: AndroidDevice, sdk: AndroidSDK, despiteLease: Bool
    ) async -> Result<Void, CommandLineToolError>

    /// It keeps the data of an app that is there already.
    func install(
        _ archive: AndroidPackageArchive, on device: AndroidDevice, sdk: AndroidSDK, opensApp: Bool, despiteLease: Bool
    ) async -> Result<InstalledPackage, CommandLineToolError>
}

/// An app that was installed. Whether it was also opened is another matter.
public enum InstalledPackage: Equatable, Sendable {
    case installed
    case opened
    /// Why.
    case notOpened(String)
}

public struct AndroidPackageArchive: Equatable, Sendable, Identifiable {
    public let fileURL: URL

    public init(fileURL: URL) {
        self.fileURL = fileURL
    }

    public var id: String {
        fileURL.path
    }

    public var displayName: String {
        fileURL.lastPathComponent
    }
}

public enum AndroidAppAction: CaseIterable, Equatable, Sendable {
    case start
    case forceStop
    case restart
    case clearData
    case clearDataAndRestart
    case uninstall

    public var displayName: String {
        switch self {
        case .start:
            "Start App"
        case .forceStop:
            "Kill App"
        case .restart:
            "Restart App"
        case .clearData:
            "Clear App Data"
        case .clearDataAndRestart:
            "Clear App Data and Restart"
        case .uninstall:
            "Uninstall App"
        }
    }

    public var completedDescription: String {
        switch self {
        case .start:
            "Started"
        case .forceStop:
            "Killed"
        case .restart:
            "Restarted"
        case .clearData:
            "Cleared app data for"
        case .clearDataAndRestart:
            "Cleared app data and restarted"
        case .uninstall:
            "Uninstalled"
        }
    }
}

public struct AndroidForegroundApplication: Equatable, Sendable {
    public let packageID: String

    public init(packageID: String) {
        self.packageID = packageID
    }
}

public struct AndroidDeepLink: Equatable, Sendable {
    public let uri: String
    public let targetPackageID: String?

    public init?(uri: String, targetPackageID: String? = nil) {
        let trimmedURI = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedURI.isEmpty,
              !trimmedURI.contains(where: \.isWhitespace),
              let parsedURL = URL(string: trimmedURI),
              let scheme = parsedURL.scheme,
              !scheme.isEmpty else {
            return nil
        }

        if ["http", "https"].contains(scheme.lowercased()), parsedURL.host == nil {
            return nil
        }

        let trimmedPackageID = targetPackageID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !trimmedPackageID.contains(where: \.isWhitespace) else {
            return nil
        }

        self.uri = trimmedURI
        self.targetPackageID = trimmedPackageID.isEmpty ? nil : trimmedPackageID
    }
}

public enum AndroidDeviceSettingAction: CaseIterable, Equatable, Sendable {
    case openSystemSettings
    case toggleDarkTheme
    case enableDarkTheme
    case enableLightTheme
    case enableGestureNavigation
    case enableThreeButtonNavigation
    case showLayoutBounds
    case hideLayoutBounds
    case showGPURenderingBars
    case hideGPURenderingBars

    public var completedDescription: String {
        switch self {
        case .openSystemSettings:
            "Android Settings opened"
        case .toggleDarkTheme:
            "Dark theme toggled"
        case .enableDarkTheme:
            "Dark theme enabled"
        case .enableLightTheme:
            "Light theme enabled"
        case .enableGestureNavigation:
            "Gesture navigation enabled"
        case .enableThreeButtonNavigation:
            "Three-button navigation enabled"
        case .showLayoutBounds:
            "Layout bounds shown"
        case .hideLayoutBounds:
            "Layout bounds hidden"
        case .showGPURenderingBars:
            "GPU rendering bars shown"
        case .hideGPURenderingBars:
            "GPU rendering bars hidden"
        }
    }
}
