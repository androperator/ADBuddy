import ADBuddyCore
import Foundation
import Observation

@MainActor
@Observable
final class EmulatorTweaksStore {
    private(set) var status: EmulatorTweaksStatus?
    private(set) var isBusy = false
    private(set) var message: String?

    func run(_ command: EmulatorTweaksService.Command, nodePath: String, acceptsSigning: Bool = false) async {
        guard !isBusy else { return }
        isBusy = true
        message = nil
        defer { isBusy = false }
        do {
            if command == .apply && !acceptsSigning {
                throw EmulatorCreationError("Applying tweaks requires acknowledgment of ad-hoc signing.")
            }
            guard case .found(let sdk) = AndroidSDKLocator().resolve() else {
                throw EmulatorCreationError("Android SDK is unavailable. Check ANDROID_HOME or install the SDK in ~/Library/Android/sdk.")
            }
            let (node, _) = try EmulatorHelperInvocation.resolveNode(nodePath: nodePath)
            let service = EmulatorTweaksService(sdk: sdk, node: node)
            let legacyConfiguration = URL(fileURLWithPath: sdk.rootPath)
                .appendingPathComponent("emulator/qemu/darwin-aarch64/.emulator-tweaks-launch.json")
            if FileManager.default.fileExists(atPath: legacyConfiguration.path) {
                let legacy = try await service.run(.status)
                guard legacy.canRestore else {
                    throw EmulatorCreationError("The SDK has an older appearance launcher with no usable backup. Reinstall Android Emulator in Android Studio’s SDK Manager to restore the stock launcher.")
                }
                switch command {
                case .status:
                    status = legacy
                    return
                case .restore:
                    status = try await service.run(.restore)
                    return
                case .apply:
                    _ = try await service.run(.restore)
                }
            }
            guard let appearance = try? EmulatorAppearanceSDK(stock: sdk) else {
                status = try await service.run(.status)
                return
            }
            if command == .restore {
                try appearance.disable()
                status = try await service.run(.status)
                return
            }
            if command == .apply {
                // Copying a full emulator package can take time.
                try await Task.detached { try appearance.prepare() }.value
            } else if !appearance.isEnabled {
                status = try await service.run(.status)
                return
            }
            let privateService = EmulatorTweaksService(sdk: appearance.sdk, node: node, backupDirectory: appearance.backupDirectory)
            status = try await privateService.run(command, acceptsSigning: acceptsSigning)
            if command == .apply { try appearance.enable() }
        } catch {
            status = nil
            message = error.localizedDescription
            AppLogger.emulator.error("Emulator tweaks failed: \(error.localizedDescription, privacy: .public)")
        }
    }
}
