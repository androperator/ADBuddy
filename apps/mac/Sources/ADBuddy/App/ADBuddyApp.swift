import AppKit
import SwiftUI

@main
struct ADBuddyApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @FocusedValue(\.logcatSearchAction) private var logcatSearchAction
    @State private var desktopHeadUnit: DesktopHeadUnitStore
    @State private var deviceStore: DeviceStore
    @State private var emulatorStore: EmulatorStore
    @State private var preferences: AppPreferences
    @State private var apkInstallationStore: APKInstallationStore
    @State private var droidSimStore: DroidSimStore

    init() {
        UserDefaults.standard.set(false, forKey: "NSFullScreenMenuItemEverywhere")
        let preferences = AppPreferences()
        preferences.syncCaptureSettings()
        _preferences = State(initialValue: preferences)
        let deviceStore = DeviceStore(preferences: preferences)
        let emulatorStore = EmulatorStore()
        emulatorStore.follow(deviceStore)
        let desktopHeadUnit = DesktopHeadUnitStore()
        _desktopHeadUnit = State(initialValue: desktopHeadUnit)
        _deviceStore = State(initialValue: deviceStore)
        _emulatorStore = State(initialValue: emulatorStore)
        _apkInstallationStore = State(initialValue: APKInstallationStore())
        let droidSimStore = DroidSimStore()
        _droidSimStore = State(initialValue: droidSimStore)
        Task { await droidSimStore.refreshAvailability() }
        // Not from a window: the menu bar item can record and mirror without one.
        appDelegate.prepareToQuit = {
            async let recording = deviceStore.stopScreenRecordingToQuit()
            async let mirrors: Void = deviceStore.mirrors.stopAll()
            await desktopHeadUnit.stopAll()
            await mirrors
            await preferences.captureSettingsAreSaved()
            if let problem = await recording {
                Self.tell("There Was a Problem With Your Recording", problem)
            }
        }
        AppLogger.lifecycle.info("ADBuddy launch requested")
    }

    private static func tell(_ title: String, _ text: String) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = text
        NSApp.activate(ignoringOtherApps: true)
        alert.runModal()
    }

    var body: some Scene {
        let connectedDeviceCount = deviceStore.devices.count
        let mainWindowContentSize = DeviceListLayout.mainWindowContentSize(
            for: deviceStore.status,
            connectedDeviceCount: connectedDeviceCount,
            virtualDeviceCount: displayedVirtualDeviceCount
        )

        // A WindowGroup would open another main window for every APK opened from Finder.
        Window("ADBuddy", id: "main") {
            ContentView()
                .frame(minWidth: DeviceListLayout.windowWidth)
                .environment(desktopHeadUnit)
                .environment(deviceStore)
                .environment(emulatorStore)
                .environment(preferences)
                .environment(apkInstallationStore)
                .environment(droidSimStore)
                .overlay(alignment: .topLeading) {
                    MainWindowSizer(targetContentSize: mainWindowContentSize)
                        .frame(width: 0, height: 0)
                        .allowsHitTesting(false)
                }
                .task {
                    deviceStore.start()
                    emulatorStore.start()
                }
                .onAppear {
                    appDelegate.setAPKDocumentHandler { fileURLs in
                        guard let fileURL = fileURLs.first else {
                            return
                        }
                        apkInstallationStore.presentInstaller(for: fileURL)
                    }
                }
        }
        .defaultSize(
            width: DeviceListLayout.windowWidth,
            height: DeviceListLayout.unavailableContentHeight
        )
        .windowResizability(.contentMinSize)
        .commands {
            CommandGroup(replacing: .appInfo) {
                Button("About ADBuddy") {
                    ADBuddyAboutPanel.present()
                }
            }

            CommandGroup(replacing: .newItem) {}
        }

        Settings {
            SettingsView(preferences: preferences)
        }

        WindowGroup(for: LogcatWindowID.self) { $windowID in
            if let windowID {
                LogcatWindowView(windowID: windowID)
                    .environment(deviceStore)
                    .environment(preferences)
                    .overlay(alignment: .topLeading) {
                        FullScreenWindowDisabler()
                            .frame(width: 0, height: 0)
                            .allowsHitTesting(false)
                    }
            }
        }
        .defaultSize(width: 920, height: 600)
        .windowResizability(.contentMinSize)
        .commands {
            CommandGroup(after: .toolbar) {
                Button("Find in Logcat") {
                    logcatSearchAction?()
                }
                .keyboardShortcut("f", modifiers: .command)
                .disabled(logcatSearchAction == nil)
            }
        }

        MenuBarExtra(isInserted: $preferences.showInMenuBar) {
            MenuBarContentView(
                prepareForWindowPresentation: appDelegate.prepareForWindowPresentation
            )
                .environment(deviceStore)
                .environment(emulatorStore)
                .environment(preferences)
                .environment(apkInstallationStore)
                .environment(droidSimStore)
        } label: {
            if deviceStore.hasActiveScreenRecording {
                Image(systemName: "stop.fill")
            } else {
                ADBuddyMenuBarGlyph()
            }
        }
        .menuBarExtraStyle(.menu)
    }

    private var displayedVirtualDeviceCount: Int {
        guard case .ready = emulatorStore.status else {
            return 0
        }
        return emulatorStore.virtualDevices.filter {
            if case .running = $0.status {
                return false
            }
            return true
        }.count
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    var prepareToQuit: (@MainActor () async -> Void)?

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let prepareToQuit else { return .terminateNow }
        Task { @MainActor in
            await prepareToQuit()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    private var apkDocumentHandler: (([URL]) -> Void)?
    private var pendingAPKDocumentURLs: [URL] = []

    func applicationWillFinishLaunching(_ notification: Notification) {
        NSWindow.allowsAutomaticWindowTabbing = false
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(windowDidBecomeKey(_:)),
            name: NSWindow.didBecomeKeyNotification,
            object: nil
        )
        NotificationCenter.default.addObserver(
            self,
            selector: #selector(windowWillClose(_:)),
            name: NSWindow.willCloseNotification,
            object: nil
        )
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        AppLogger.lifecycle.info("ADBuddy application launched")
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        false
    }

    @MainActor
    @objc private func windowDidBecomeKey(_ notification: Notification) {
        setApplicationActivationPolicy(.regular)
    }

    @MainActor
    @objc private func windowWillClose(_ notification: Notification) {
        perform(#selector(hideDockIconIfNoWindowsRemain), with: nil, afterDelay: 0)
    }

    @MainActor
    @objc private func hideDockIconIfNoWindowsRemain() {
        guard !NSApp.windows.contains(where: \.isVisible) else {
            return
        }
        setApplicationActivationPolicy(.accessory)
    }

    @MainActor
    private func setApplicationActivationPolicy(_ activationPolicy: NSApplication.ActivationPolicy) {
        guard NSApp.activationPolicy() != activationPolicy else {
            return
        }

        guard NSApp.setActivationPolicy(activationPolicy) else {
            AppLogger.lifecycle.error("Could not update the application activation policy")
            return
        }

        AppLogger.lifecycle.info("Updated the application activation policy")
    }

    @MainActor
    func prepareForWindowPresentation() {
        setApplicationActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        let apkURLs = urls.filter {
            $0.isFileURL && $0.pathExtension.caseInsensitiveCompare("apk") == .orderedSame
        }
        guard !apkURLs.isEmpty else {
            return
        }

        setApplicationActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
        if let apkDocumentHandler {
            apkDocumentHandler(apkURLs)
        } else {
            pendingAPKDocumentURLs.append(contentsOf: apkURLs)
        }
    }

    func setAPKDocumentHandler(_ handler: @escaping ([URL]) -> Void) {
        apkDocumentHandler = handler
        guard !pendingAPKDocumentURLs.isEmpty else {
            return
        }

        let pendingURLs = pendingAPKDocumentURLs
        pendingAPKDocumentURLs = []
        handler(pendingURLs)
    }
}
