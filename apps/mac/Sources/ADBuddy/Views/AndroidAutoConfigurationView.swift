import ADBuddyCore
import AppKit
import SwiftUI

struct AndroidAutoConfigurationView: View {
    @Environment(DeviceStore.self) private var devices
    @Environment(AppPreferences.self) private var preferences
    @Environment(DesktopHeadUnitStore.self) private var store
    private var serial: String { store.selectedSerial }
    @State private var showsSetupHelp = false
    @State private var showsDetails = false
    @State private var asksAboutLicenses = false

    private var availableDevices: [AndroidDevice] { devices.devices.filter(\.supportsSystemActions) }
    private var device: AndroidDevice? { availableDevices.first { $0.serial == serial } }
    private var canCheck: Bool { store.activeSerial == nil && !store.isChecking && !store.isInstalling && !store.isOpening }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ScrollView {
                configuration
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 24)
                    .padding(.vertical, 16)
            }
            .clipped()
            .padding(.top, 12)
            Divider()
            actions
                .padding(.horizontal, 24)
                .padding(.vertical, 12)
        }
        .task(id: device?.id) {
            await store.check(device, sdk: devices.resolvedSDK, clearMessage: false)
        }
        .task {
            if serial.isEmpty { store.selectDevice(availableDevices.first?.serial ?? "") }
        }
        .alert("Download the Desktop Head Unit?", isPresented: $asksAboutLicenses) {
            Button("Accept and Download") {
                store.installAcceptingLicenses(checking: device, sdk: devices.resolvedSDK, javaHome: preferences.emulatorJavaHome)
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("It shows Android Auto on this Mac. Downloading it into your Android SDK accepts the licenses of the Android SDK.")
        }
        .onChange(of: availableDevices.map(\.serial)) { _, serials in
            if store.activeSerial == nil, !serials.contains(serial) { store.selectDevice(serials.first ?? "") }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            recheckOnFocus()
        }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { notification in
            if let title = (notification.object as? NSWindow)?.title, ["Create Android Emulator", "Android Auto"].contains(title) { recheckOnFocus() }
        }
    }

    private func recheckOnFocus() {
        guard canCheck else { return }
        Task { await store.check(device, sdk: devices.resolvedSDK, clearMessage: false) }
    }

    private var configuration: some View {
        VStack(alignment: .leading, spacing: 16) {
            Picker("Android device", selection: Binding(get: { serial }, set: { store.selectDevice($0) })) {
                Text("Choose a device").tag("")
                ForEach(availableDevices) { device in Text(device.displayName).tag(device.serial) }
            }
            .disabled(store.activeSerial != nil)

            readiness

            if store.message != nil {
                HStack {
                    Label(store.connectionEnded ? "Connection ended" : "Setup needs attention", systemImage: "exclamationmark.circle")
                    Button("Details") { showsDetails = true }
                        .buttonStyle(.link)
                        .popover(isPresented: $showsDetails) {
                            ScrollView {
                                Text(store.message ?? "")
                                    .textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .padding().frame(width: 360, height: 180)
                        }
                }
            }

            DisclosureGroup("Setup help", isExpanded: $showsSetupHelp) {
                VStack(alignment: .leading, spacing: 8) {
                    Text("Use an updated Android Auto app on a phone or Google Play emulator. The emulator's preinstalled stub requires an update from Google Play.")
                    Text("In Android Auto settings, tap Version ten times to enable developer mode, then choose Start head unit server from the menu. Enable Add new cars and keep the device unlocked. Complete connection prompts on the device.")
                    Link("Android Auto setup guide", destination: URL(string: "https://developer.android.com/training/cars/testing/dhu")!)
                }
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, 8)
            }
        }
    }

    @ViewBuilder private var readiness: some View {
        if store.activeSerial != nil {
            Label("Session in progress", systemImage: "display")
        } else if store.isInstalled == false {
            statusRow("Desktop Head Unit", value: "Not installed") {
                Button("Install…") { asksAboutLicenses = true }.disabled(store.isInstalling)
            }
            // Not in the question itself: any button of an alert closes it.
            Link("Read the Android SDK license terms", destination: URL(string: "https://developer.android.com/studio/terms")!)
                .font(.caption)
        } else if store.isChecking {
            ProgressView("Checking device…").controlSize(.small)
        } else if let app = store.app {
            if !app.isFull {
                statusRow("Android Auto", value: app.version == nil ? "Not installed" : "Update required") {
                    Button("Open Google Play") { open(.store) }.disabled(store.isOpening)
                }
            } else if app.serverRunning == true {
                Label("Server detected", systemImage: "checkmark.circle")
            } else {
                statusRow("Android Auto", value: "Installed") { EmptyView() }
                statusRow("Head unit server", value: app.serverRunning == false ? "Not running" : "Couldn’t check") {
                    Button("Open Settings") { open(.settings) }.disabled(store.isOpening)
                }
            }
        } else if serial.isEmpty {
            Text("Connect an Android device.").foregroundStyle(.secondary)
        }
    }

    private func open(_ page: AndroidAutoPage) {
        if let device { store.open(page, on: device, sdk: devices.resolvedSDK) }
    }

    private func statusRow<Action: View>(_ label: String, value: String, @ViewBuilder action: () -> Action) -> some View {
        HStack {
            Text(label).foregroundStyle(.secondary).frame(width: 124, alignment: .leading)
            Text(value)
            Spacer()
            action()
        }
    }

    private var actions: some View {
        HStack {
            if store.isInstalling {
                ProgressView("Downloading the Desktop Head Unit…").controlSize(.small)
            } else if store.activeSerial == nil {
                Button(store.connectionEnded ? "Check Device" : "Check Again") {
                    Task { await store.check(device, sdk: devices.resolvedSDK) }
                }.disabled(!canCheck)
            }
            Spacer()
            if store.activeSerial != nil {
                Button("Stop") { store.stop() }
            } else {
                Button("Start Android Auto") {
                    if let device { store.start(device: device, sdk: devices.resolvedSDK) }
                }
                .disabled(!canCheck || store.app?.canStart != true || store.isInstalled != true || device == nil)
                .keyboardShortcut(.defaultAction)
            }
        }
    }
}
