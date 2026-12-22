import SwiftUI

struct DroidSimLauncherSheet: View {
    let store: DroidSimStore
    let sdk: AndroidSDK?

    @State private var profile = DroidSimService.defaultProfile

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Open App in DroidSim")
                .font(.title3.weight(.semibold))

            HStack(spacing: 10) {
                Image(systemName: "shippingbox")
                    .font(.title2)
                    .foregroundStyle(.secondary)
                VStack(alignment: .leading, spacing: 2) {
                    Text(store.archive?.displayName ?? "Drop an APK here")
                        .fontWeight(.medium)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    if let archive = store.archive {
                        Text(archive.fileURL.deletingLastPathComponent().path)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
                Spacer()
                Button("Choose APK…", action: chooseAPK)
            }
            .padding(12)
            .background(.quaternary.opacity(0.5), in: RoundedRectangle(cornerRadius: 8))
            .apkDropTarget(isEnabled: !store.isOpening, receiveAPK: store.chooseArchive)
            .disabled(store.isOpening)

            Picker("Device profile", selection: $profile) {
                ForEach(store.profiles, id: \.self) { profile in
                    Text(DroidSimProfileName.displayName(for: profile)).tag(profile)
                }
            }
            .disabled(store.isOpening)

            HStack {
                if store.isOpening {
                    ProgressView()
                        .controlSize(.small)
                }
                Spacer()
                Button("Cancel", action: store.dismissLauncher)
                    .keyboardShortcut(.cancelAction)
                    .disabled(store.isOpening)
                Button("Open") {
                    Task { await store.open(profile: profile, sdk: sdk) }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(store.archive == nil || store.isOpening)
            }
        }
        .padding(20)
        .frame(width: 460)
    }

    private func chooseAPK() {
        guard let fileURL = APKFilePicker.chooseAPK(message: "Choose one .apk file to open in DroidSim.") else {
            return
        }
        store.chooseArchive(at: fileURL)
    }
}

enum DroidSimProfileName {
    static func displayName(for profile: String) -> String {
        switch profile {
        case "auto":
            "Automotive"
        case "phone-small":
            "Small Phone"
        case "tv":
            "TV"
        case "wear":
            "Wear OS"
        case "phone", "foldable", "tablet":
            profile.capitalized
        default:
            profile
        }
    }
}
