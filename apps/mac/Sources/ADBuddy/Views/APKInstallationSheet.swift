import SwiftUI

struct APKInstallationSheet: View {
    let archive: AndroidPackageArchive
    let devices: [AndroidDevice]
    let installationDevices: [AndroidDevice]
    let deviceDisplayName: (AndroidDevice) -> String
    let preferredDeviceID: AndroidDevice.ID?
    let deviceStates: [AndroidDevice.ID: APKInstallationDeviceState]
    let isInstalling: Bool
    /// Empty when DroidSim is not set up on this Mac.
    let droidSimProfiles: [String]
    let droidSimOpening: DroidSimOpening?
    let dismiss: () -> Void
    let install: (_ devices: [AndroidDevice], _ droidSimProfile: String?, _ openAfterInstall: Bool) -> Void

    @State private var selectedDeviceIDs: Set<AndroidDevice.ID>
    @State private var isDroidSimSelected: Bool
    @State private var droidSimProfile = DroidSimOpening.defaultProfile
    @State private var installsOnDroidSim = false
    @State private var openAfterInstall = false
    @State private var validationMessage: String?

    init(
        archive: AndroidPackageArchive,
        devices: [AndroidDevice],
        installationDevices: [AndroidDevice],
        deviceDisplayName: @escaping (AndroidDevice) -> String,
        preferredDeviceID: AndroidDevice.ID?,
        deviceStates: [AndroidDevice.ID: APKInstallationDeviceState],
        isInstalling: Bool,
        droidSimProfiles: [String],
        droidSimOpening: DroidSimOpening?,
        dismiss: @escaping () -> Void,
        install: @escaping ([AndroidDevice], String?, Bool) -> Void
    ) {
        self.archive = archive
        self.devices = devices
        self.installationDevices = installationDevices
        self.deviceDisplayName = deviceDisplayName
        self.preferredDeviceID = preferredDeviceID
        self.deviceStates = deviceStates
        self.isInstalling = isInstalling
        self.droidSimProfiles = droidSimProfiles
        self.droidSimOpening = droidSimOpening
        self.dismiss = dismiss
        self.install = install

        let selected = DeviceSelection.initial(preferred: preferredDeviceID, in: devices)
        _selectedDeviceIDs = State(initialValue: selected.map { [$0] } ?? [])
        _isDroidSimSelected = State(initialValue: selected == nil && !droidSimProfiles.isEmpty)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Install APK")
                .font(.title3.weight(.semibold))

            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "shippingbox")
                    .font(.title2)
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 2) {
                    Text(archive.displayName)
                        .fontWeight(.medium)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text(archive.fileURL.deletingLastPathComponent().path)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
            }

            VStack(alignment: .leading, spacing: 8) {
                Text("Install on")
                    .font(.headline)

                ForEach(devices) { device in
                    Toggle(isOn: selectionBinding(for: device)) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(deviceDisplayName(device))
                            Text(device.serial)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .toggleStyle(.checkbox)
                    .disabled(isInstalling)
                }

                if !droidSimProfiles.isEmpty {
                    droidSimRow
                }
            }

            Divider()
                .padding(.vertical, 2)

            Toggle("Open after install", isOn: $openAfterInstall)
                .help("Launches the installed app after a successful install when available.")
                .disabled(isInstalling || selectedDeviceIDs.isEmpty)

            if !deviceStates.isEmpty {
                Divider()
                installationStates
            }

            if let validationMessage {
                Text(validationMessage)
                    .font(.caption)
                    .foregroundStyle(.red)
            }

            HStack {
                if isInstalling {
                    ProgressView()
                        .controlSize(.small)
                    Text("Installing APK…")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }

                Spacer()

                Button(deviceStates.isEmpty ? "Cancel" : "Done", action: dismiss)
                    .keyboardShortcut(.cancelAction)
                    .disabled(isInstalling)

                if deviceStates.isEmpty {
                    Button("Install", action: submit)
                        .keyboardShortcut(.defaultAction)
                        .disabled(isInstalling)
                }
            }
        }
        .padding(20)
        .frame(width: 520)
        .onChange(of: devices) { _, devices in
            selectedDeviceIDs = DeviceSelection.updated(selectedDeviceIDs, in: devices)
        }
        // Right after a launch, this is not known at once.
        .onChange(of: droidSimProfiles.isEmpty) { _, isUnavailable in
            if !isUnavailable, selectedDeviceIDs.isEmpty { isDroidSimSelected = true }
        }
    }

    private var droidSimRow: some View {
        HStack {
            Toggle(isOn: $isDroidSimSelected) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("DroidSim")
                    Text("Opens the app in its own window")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            .toggleStyle(.checkbox)

            Spacer()

            Picker("DroidSim device profile", selection: $droidSimProfile) {
                ForEach(droidSimProfiles, id: \.self) { profile in
                    Text(DroidSimProfileName.displayName(for: profile)).tag(profile)
                }
            }
            .labelsHidden()
            .fixedSize()
            .disabled(!isDroidSimSelected)
        }
        .disabled(isInstalling)
    }

    private var installationStates: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Installation status")
                .font(.headline)

            ForEach(installationDevices) { device in
                if let state = deviceStates[device.id] {
                    statusRow(name: deviceDisplayName(device), detail: statusDetail(for: state)) {
                        statusImage(for: state)
                    }
                }
            }

            if installsOnDroidSim, let droidSimOpening {
                statusRow(
                    name: "DroidSim \(DroidSimProfileName.displayName(for: droidSimOpening.profile))",
                    detail: statusDetail(for: droidSimOpening.state)
                ) {
                    statusImage(for: droidSimOpening.state)
                }
            }
        }
    }

    private func statusRow(
        name: String,
        detail: String,
        @ViewBuilder image: () -> some View
    ) -> some View {
        HStack(alignment: .top, spacing: 8) {
            image()
            VStack(alignment: .leading, spacing: 2) {
                Text(name)
                    .font(.subheadline.weight(.medium))
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func selectionBinding(for device: AndroidDevice) -> Binding<Bool> {
        Binding(
            get: { selectedDeviceIDs.contains(device.id) },
            set: { isSelected in
                if isSelected {
                    selectedDeviceIDs.insert(device.id)
                } else {
                    selectedDeviceIDs.remove(device.id)
                }
            }
        )
    }

    @ViewBuilder
    private func statusImage(for state: APKInstallationDeviceState) -> some View {
        switch state {
        case .installing:
            ProgressView()
                .controlSize(.small)
        case .succeeded:
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(.green)
        case .failed:
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
        }
    }

    private func statusDetail(for state: APKInstallationDeviceState) -> String {
        switch state {
        case .installing:
            "Installing"
        case .succeeded(let outcome):
            switch outcome {
            case .installed:
                "Installed"
            case .opened:
                "Installed and opened"
            case .notOpened(let message):
                message
            }
        case .failed(let message):
            message
        }
    }

    @ViewBuilder
    private func statusImage(for state: DroidSimOpening.State) -> some View {
        switch state {
        case .opening:
            ProgressView()
                .controlSize(.small)
        case .opened:
            Image(systemName: "checkmark.circle.fill")
                .foregroundStyle(.green)
        case .failed:
            Image(systemName: "exclamationmark.triangle.fill")
                .foregroundStyle(.orange)
        }
    }

    private func statusDetail(for state: DroidSimOpening.State) -> String {
        switch state {
        case .opening:
            "Opening"
        case .opened:
            "Opened in its own window"
        case .failed(let message):
            message
        }
    }

    private func submit() {
        let selectedDevices = devices.filter { selectedDeviceIDs.contains($0.id) }
        let profile = isDroidSimSelected && !droidSimProfiles.isEmpty ? droidSimProfile : nil
        guard !selectedDevices.isEmpty || profile != nil else {
            validationMessage = "Select at least one device."
            return
        }

        validationMessage = nil
        installsOnDroidSim = profile != nil
        install(selectedDevices, profile, openAfterInstall)
    }
}
