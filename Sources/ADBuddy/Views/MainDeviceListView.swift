import SwiftUI

struct MainDeviceListView: View {
    let connectedDevices: [AndroidDevice]
    let virtualDevices: [AndroidVirtualDevice]
    let emulatorStatus: EmulatorDiscoveryStatus
    let deviceStore: DeviceStore
    let emulatorStore: EmulatorStore
    let apkInstallationStore: APKInstallationStore
    let droidSimStore: DroidSimStore
    let openLogcat: (AndroidDevice) -> Void
    let activeAutoSerial: String?
    let openAndroidAuto: (AndroidDevice) -> Void
    let stopAndroidAuto: () -> Void

    var body: some View {
        List {
            Section {
                if connectedDevices.isEmpty {
                    EmptyDeviceSectionRow(
                        title: "No Android devices connected",
                        systemImage: "cable.connector.slash"
                    )
                } else {
                    ForEach(connectedDevices) { device in
                        ConnectedDeviceRow(
                            device: device,
                            deviceDetails: deviceStore.deviceDetails(for: device),
                            virtualDevice: runningVirtualDevice(for: device),
                            diskUsageBytes: runningVirtualDevice(for: device).flatMap { emulatorStore.diskUsageBytes[$0.name] },
                            leaseState: runningVirtualDevice(for: device).flatMap { emulatorStore.leaseStates[$0.name] },
                            requestClearLease: {
                                guard let virtualDevice = runningVirtualDevice(for: device) else {
                                    return
                                }
                                emulatorStore.requestClearLease(virtualDevice)
                            },
                            emulatorWindowPresentation: runningVirtualDevice(for: device).map {
                                emulatorStore.windowPresentation(for: $0)
                            },
                            deviceStore: deviceStore,
                            apkInstallationStore: apkInstallationStore,
                            droidSimStore: droidSimStore,
                            stopEmulator: {
                                guard let virtualDevice = runningVirtualDevice(for: device) else {
                                    return
                                }
                                emulatorStore.stop(virtualDevice)
                            },
                            revealEmulatorHostWindow: {
                                guard let virtualDevice = runningVirtualDevice(for: device) else {
                                    return
                                }
                                emulatorStore.revealHostWindow(for: virtualDevice)
                            },
                            openLogcat: openLogcat,
                            hasAutoSession: activeAutoSerial == device.serial,
                            openAndroidAuto: { openAndroidAuto(device) },
                            stopAndroidAuto: stopAndroidAuto
                        )
                    }
                }
            } header: {
                Text("Connected Android Devices")
                    .textCase(nil)
            }

            Section {
                emulatorContent
            } header: {
                Text("Android Emulators")
                    .textCase(nil)
            }
        }
        .listStyle(.inset)
        .background(NonFloatingListHeaders())
        .frame(maxHeight: .infinity)
    }

    @ViewBuilder
    private var emulatorContent: some View {
        switch emulatorStatus {
        case .loading:
            HStack(spacing: 8) {
                ProgressView()
                    .controlSize(.small)
                Text("Loading installed emulators")
                    .foregroundStyle(.secondary)
            }
            .padding(.vertical, 6)
        case .ready:
            if availableVirtualDevices.isEmpty {
                EmptyDeviceSectionRow(
                    title: virtualDevices.isEmpty
                        ? "No Android Virtual Devices"
                        : "All installed emulators are connected",
                    systemImage: "laptopcomputer.slash"
                )
            } else {
                ForEach(availableVirtualDevices) { virtualDevice in
                    VirtualDeviceRow(
                        virtualDevice: virtualDevice,
                        diskUsageBytes: emulatorStore.diskUsageBytes[virtualDevice.name],
                        leaseState: emulatorStore.leaseStates[virtualDevice.name],
                        requestClearLease: { emulatorStore.requestClearLease(virtualDevice) },
                        start: { mode in
                            emulatorStore.start(virtualDevice, mode: mode)
                        },
                        requestWipeDataAndStart: {
                            emulatorStore.requestWipeDataAndStart(virtualDevice)
                        },
                        requestDelete: { emulatorStore.requestDelete(virtualDevice) },
                        isDeleting: emulatorStore.deletingNames.contains(virtualDevice.name)
                    )
                }
            }
        case .unavailable(let failure):
            EmptyDeviceSectionRow(
                title: failure.title,
                systemImage: "exclamationmark.triangle"
            )
        }
    }

    private var availableVirtualDevices: [AndroidVirtualDevice] {
        virtualDevices.filter {
            if case .running = $0.status {
                return false
            }
            return true
        }
    }

    private func runningVirtualDevice(for device: AndroidDevice) -> AndroidVirtualDevice? {
        virtualDevices.first {
            guard case .running(let runningDevice) = $0.status else {
                return false
            }
            return runningDevice.serial == device.serial
        }
    }
}

private struct ConnectedDeviceRow: View {
    let device: AndroidDevice
    let deviceDetails: AndroidDeviceDetails?
    let virtualDevice: AndroidVirtualDevice?
    let diskUsageBytes: UInt64?
    let leaseState: EmulatorLeaseState?
    let requestClearLease: () -> Void
    let emulatorWindowPresentation: EmulatorWindowPresentation?
    let deviceStore: DeviceStore
    let apkInstallationStore: APKInstallationStore
    let droidSimStore: DroidSimStore
    let stopEmulator: () -> Void
    let revealEmulatorHostWindow: () -> Void
    let openLogcat: (AndroidDevice) -> Void
    let hasAutoSession: Bool
    let openAndroidAuto: () -> Void
    let stopAndroidAuto: () -> Void

    private let deviceIdentifierClipboard = DeviceIdentifierClipboardService()
    private let virtualDeviceFinderRevealer = AndroidVirtualDeviceFinderRevealService()

    var body: some View {
        HStack(spacing: 12) {
            HStack(spacing: 12) {
                Image(systemName: device.kind.symbolName)
                    .foregroundStyle(.secondary)
                    .frame(width: 18)

                VStack(alignment: .leading, spacing: 3) {
                    DeviceNameWithDetails(
                        name: virtualDevice?.name ?? device.displayName,
                        deviceDetails: deviceDetails,
                        diskUsageBytes: diskUsageBytes
                    )
                    deviceDetail
                    if let leaseState {
                        Text(verbatim: leaseState.label())
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .help(Text(verbatim: leaseState.label()))
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
            .onTapGesture(count: 2) {
                if device.kind == .physical, device.isUsable {
                    deviceStore.mirrorDevice(device)
                    return
                }
                guard emulatorWindowPresentation?.canRevealHostWindow == true else {
                    return
                }
                revealEmulatorHostWindow()
            }

            if let deviceDetails {
                DeviceInformationButton(deviceDetails: deviceDetails) {
                    deviceStore.loadDeviceDetails(for: device, refresh: true)
                }
            }

            if device.kind != .droidSim {
                Button {
                    deviceStore.performDeviceSetting(.toggleDarkTheme, for: device)
                } label: {
                    Label("Toggle Dark Theme", systemImage: "circle.lefthalf.filled")
                        .labelStyle(.iconOnly)
                }
                .buttonStyle(.borderless)
                .controlSize(.small)
                .accessibilityLabel("Toggle Dark Theme")
                .help("Toggle Dark Theme")
                .disabled(!device.isUsable || deviceStore.isPerformingDeviceSetting(for: device))

                Button {
                    deviceStore.performDeviceSetting(.openSystemSettings, for: device)
                } label: {
                    Label("Open Android Settings", systemImage: "gearshape")
                        .labelStyle(.iconOnly)
                }
                .buttonStyle(.borderless)
                .controlSize(.small)
                .accessibilityLabel("Open Android Settings")
                .help("Open Android Settings")
                .disabled(!device.isUsable || deviceStore.isPerformingDeviceSetting(for: device))
            }

            if device.isUsable {
                HStack(spacing: 8) {
                    DeviceActionControls(
                        isCapturing: deviceStore.isCapturingScreenshot(for: device),
                        isPreparingScreenRecording: deviceStore.isPreparingScreenRecording(for: device),
                        isScreenRecording: deviceStore.canStopScreenRecording(for: device),
                        isStoppingScreenRecording: deviceStore.isStoppingScreenRecording(for: device),
                        canStartScreenRecording: deviceStore.canStartScreenRecording(for: device),
                        showsOnlyScreenshot: device.kind == .droidSim,
                        takeScreenshot: { deviceStore.takeScreenshot(of: device) },
                        showScreenRecordingOptions: { deviceStore.presentScreenRecordingOptions(for: device) },
                        stopScreenRecording: { deviceStore.stopScreenRecording(for: device) },
                        openLogcat: { openLogcat(device) }
                    )

                    if hasAutoSession {
                        Menu("Auto") {
                            Button("Show Controls", action: openAndroidAuto)
                            Button("Stop Android Auto", action: stopAndroidAuto)
                        }
                        .menuStyle(.borderlessButton)
                        .fixedSize()
                        .help("Active Android Auto session")
                        .accessibilityLabel("Android Auto Session")
                    }

                    if device.supportsSystemActions {
                        DeviceOverflowMenu(
                            isPerformingAppAction: deviceStore.isPerformingAppAction(for: device),
                            isPerformingDeviceSetting: deviceStore.isPerformingDeviceSetting(for: device),
                            performAppAction: { deviceStore.performAppAction($0, for: device) },
                            requestUninstallForegroundApp: {
                                deviceStore.requestUninstallForegroundApp(for: device)
                            },
                            openAndroidAuto: openAndroidAuto,
                            performDeviceSetting: { deviceStore.performDeviceSetting($0, for: device) },
                            requestClearLease: leaseState?.canClear == true ? requestClearLease : nil
                        )
                    }

                    lifecycleControl
                }
            } else {
                Text(device.connectionState.displayName)
                    .font(.caption)
                    .foregroundStyle(device.connectionState.tint)
            }
        }
        .padding(.vertical, 2)
        .task(id: device) {
            deviceStore.loadDeviceDetails(for: device)
        }
        .apkDropTarget(isEnabled: device.supportsSystemActions) { fileURL in
            apkInstallationStore.presentInstaller(for: fileURL, preferredDevice: device)
        }
        .contextMenu {
            if device.isUsable, device.kind == .physical {
                Button("Mirror Device") { deviceStore.mirrorDevice(device) }
            }
            Button("Copy Device ID") {
                deviceIdentifierClipboard.copyDeviceIdentifier(device.serial)
            }

            if let virtualDevice {
                Button("Reveal in Finder") {
                    virtualDeviceFinderRevealer.revealVirtualDevice(named: virtualDevice.name)
                }
                if leaseState?.canClear == true {
                    Button("Clear Leftover Lease…", action: requestClearLease)
                }
            }
        }
    }

    @ViewBuilder
    private var deviceDetail: some View {
        HStack(spacing: 4) {
            Text(device.serial)
                .foregroundStyle(.secondary)

            if let emulatorWindowPresentation {
                Text("·")
                    .foregroundStyle(.secondary)

                Text(emulatorWindowPresentation.detail)
                    .foregroundStyle(.secondary)
            } else if device.kind == .droidSim {
                Text("· DroidSim")
                    .foregroundStyle(.secondary)
            }
        }
        .font(.caption)
    }

    @ViewBuilder
    private var lifecycleControl: some View {
        if virtualDevice != nil {
            stopControl(title: "Stop Emulator", action: stopEmulator)
        } else if device.kind == .droidSim {
            stopControl(title: "Stop DroidSim App") {
                Task { await droidSimStore.stop(device) }
            }
            .disabled(!droidSimStore.canStop(device))
        } else if device.kind == .physical {
            Button {
                deviceStore.mirrorDevice(device)
            } label: {
                Label("Mirror Device", systemImage: "rectangle.on.rectangle")
                    .labelStyle(.iconOnly)
                    .frame(
                        width: DeviceListLayout.actionControlContentHeight,
                        height: DeviceListLayout.actionControlContentHeight
                    )
            }
            .frame(
                width: DeviceListLayout.lifecycleControlWidth,
                height: DeviceListLayout.actionControlHeight
            )
            .buttonStyle(.bordered)
            .controlSize(.small)
            .help("Mirror Device")
        } else {
            Color.clear
                .frame(
                    width: DeviceListLayout.lifecycleControlWidth,
                    height: DeviceListLayout.actionControlHeight
                )
                .accessibilityHidden(true)
        }
    }

    private func stopControl(title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label(title, systemImage: "stop.fill")
                .labelStyle(.iconOnly)
                .frame(
                    width: DeviceListLayout.actionControlContentHeight,
                    height: DeviceListLayout.actionControlContentHeight
                )
        }
        .frame(
            width: DeviceListLayout.lifecycleControlWidth,
            height: DeviceListLayout.actionControlHeight
        )
        .buttonStyle(.bordered)
        .controlSize(.small)
        .tint(.red)
        .help(title)
    }
}

private struct VirtualDeviceRow: View {
    let virtualDevice: AndroidVirtualDevice
    let diskUsageBytes: UInt64?
    let leaseState: EmulatorLeaseState?
    let requestClearLease: () -> Void
    let start: (AndroidEmulatorStartMode) -> Void
    let requestWipeDataAndStart: () -> Void
    let requestDelete: () -> Void
    let isDeleting: Bool

    private let virtualDeviceFinderRevealer = AndroidVirtualDeviceFinderRevealService()

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "laptopcomputer")
                .foregroundStyle(.secondary)
                .frame(width: 18)

            DeviceIdentityView(
                name: virtualDevice.name,
                detail: statusDetail,
                deviceDetails: virtualDevice.deviceDetails,
                diskUsageBytes: diskUsageBytes,
                detailTint: statusTint
            )

            Spacer()

            if let deviceDetails = virtualDevice.deviceDetails {
                DeviceInformationButton(deviceDetails: deviceDetails)
            }

            if isDeleting {
                ProgressView().controlSize(.small).help("Deleting Emulator")
            } else {
                lifecycleControls
            }
        }
        .help(Text(verbatim: leaseState?.label() ?? ""))
        .contentShape(Rectangle())
        .padding(.vertical, 2)
        .onTapGesture(count: 2) {
            guard !isDeleting, case .stopped = virtualDevice.status else {
                return
            }
            start(.quickBoot)
        }
        .contextMenu {
            Button("Reveal in Finder") {
                virtualDeviceFinderRevealer.revealVirtualDevice(named: virtualDevice.name)
            }
            if case .stopped = virtualDevice.status {
                if leaseState?.canClear == true {
                    Button("Clear Leftover Lease…", action: requestClearLease)
                }
                Button("Delete Emulator…", role: .destructive, action: requestDelete).disabled(isDeleting)
            }
        }
    }

    private var statusDetail: String {
        if isDeleting { return "Deleting…" }
        return switch virtualDevice.status {
        case .stopped:
            leaseState.map { "Stopped · \($0.label())" } ?? "Stopped"
        case .starting:
            "Starting"
        case .running(let device):
            "Running · \(device.serial)"
        case .stopping(let device):
            "Stopping · \(device.serial)"
        }
    }

    private var statusTint: Color {
        switch virtualDevice.status {
        case .stopped:
            .secondary
        case .starting, .stopping:
            .orange
        case .running:
            .green
        }
    }

    @ViewBuilder
    private var lifecycleControls: some View {
        switch virtualDevice.status {
        case .stopped:
            HStack(spacing: 8) {
                EmulatorOverflowMenu(
                    coldBoot: { start(.coldBoot) },
                    requestWipeDataAndStart: requestWipeDataAndStart,
                    requestDelete: requestDelete,
                    requestClearLease: leaseState?.canClear == true ? requestClearLease : nil
                )

                Button {
                    start(.quickBoot)
                } label: {
                    Label("Start Emulator", systemImage: "play.fill")
                        .labelStyle(.iconOnly)
                        .frame(
                            width: DeviceListLayout.actionControlContentHeight,
                            height: DeviceListLayout.actionControlContentHeight
                        )
                }
                .frame(
                    width: DeviceListLayout.lifecycleControlWidth,
                    height: DeviceListLayout.actionControlHeight
                )
                .buttonStyle(.bordered)
                .controlSize(.small)
                .help("Start Emulator (Quick Boot)")
            }
        case .starting:
            ProgressView()
                .controlSize(.small)
                .help("Starting Emulator")
        case .running:
            EmptyView()
        case .stopping:
            ProgressView()
                .controlSize(.small)
                .help("Stopping Emulator")
        }
    }

}

private struct EmptyDeviceSectionRow: View {
    let title: String
    let systemImage: String

    var body: some View {
        Label(title, systemImage: systemImage)
            .font(.subheadline)
            .foregroundStyle(.secondary)
            .padding(.vertical, 8)
    }
}

private struct DeviceIdentityView: View {
    let name: String
    let detail: String
    var deviceDetails: AndroidDeviceDetails?
    var diskUsageBytes: UInt64?
    var detailTint: Color = .secondary

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            DeviceNameWithDetails(name: name, deviceDetails: deviceDetails, diskUsageBytes: diskUsageBytes)
            Text(detail)
                .font(.caption)
                .foregroundStyle(detailTint)
                .lineLimit(1)
                .truncationMode(.tail)
        }
    }
}

private struct DeviceNameWithDetails: View {
    let name: String
    let deviceDetails: AndroidDeviceDetails?
    var diskUsageBytes: UInt64?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(name)
                .fontWeight(.medium)
                .lineLimit(1)
                .truncationMode(.tail)

            if let deviceDetails {
                Text(deviceDetails.displayText)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: false)
            }
            if let diskUsageBytes {
                Text("· " + String(format: "%.1f GiB", Double(diskUsageBytes) / 1_073_741_824))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize()
                    .help("Disk space used by this emulator’s files and snapshots; excludes shared SDK system images.")
            }
        }
    }
}

private struct DeviceInformationButton: View {
    let deviceDetails: AndroidDeviceDetails
    var refresh: () -> Void = {}

    @State private var isPresentingDeviceInformation = false

    var body: some View {
        Button {
            refresh()
            isPresentingDeviceInformation = true
        } label: {
            Label("Show Device Information", systemImage: "info.circle")
                .labelStyle(.iconOnly)
        }
        .buttonStyle(.borderless)
        .controlSize(.small)
        .accessibilityLabel("Show Device Information")
        .help("Show Device Information")
        .popover(isPresented: $isPresentingDeviceInformation) {
            DeviceInformationPopover(deviceDetails: deviceDetails)
        }
    }
}

private struct DeviceInformationPopover: View {
    let deviceDetails: AndroidDeviceDetails

    @ViewBuilder
    private func screenRows(_ screen: AndroidDeviceScreen) -> some View {
        GridRow {
            Text("Physical pixels").foregroundStyle(.secondary)
            Text("\(screen.physicalPixelSize.width) × \(screen.physicalPixelSize.height) px")
        }
        GridRow {
            Text("Logical size").foregroundStyle(.secondary)
            Text("\(screen.dpSize.width) × \(screen.dpSize.height) dp")
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Device Information")
                .font(.headline)

            Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 8) {
                GridRow {
                    Text("Android")
                        .foregroundStyle(.secondary)
                    Text("\(deviceDetails.androidVersion) (API \(deviceDetails.apiLevel))")
                }

                if let language = deviceDetails.languageDisplayText {
                    GridRow {
                        Text("Language")
                            .foregroundStyle(.secondary)
                        Text(language)
                    }
                }

                if deviceDetails.displays.count > 1 {
                    ForEach(Array(deviceDetails.displays.enumerated()), id: \.element.id) { index, display in
                        GridRow {
                            Text(deviceDetails.displays.count == 2
                                 ? (index == 0 ? "Inner screen (unfolded)" : "Outer screen (folded)")
                                 : "Screen \(index + 1)")
                                .fontWeight(.medium)
                            Text("")
                        }
                        screenRows(display.screen)
                    }
                } else if let screen = deviceDetails.screen {
                    screenRows(screen)
                }
            }

            if deviceDetails.screen?.usesDisplayOverride == true {
                Text(deviceDetails.displays.count > 1
                     ? "Android display overrides are active. Screen sizes above use the built-in display defaults."
                     : "Android display overrides are active.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(16)
        .frame(minWidth: 280, alignment: .leading)
    }
}
