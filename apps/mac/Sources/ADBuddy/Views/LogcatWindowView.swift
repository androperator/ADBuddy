import SwiftUI

struct LogcatWindowView: View {
    @Environment(DeviceStore.self) private var deviceStore
    @Environment(AppPreferences.self) private var preferences

    let windowID: LogcatWindowID
    @State private var logcatStore: LogcatStore
    @State private var isSearchPresented = false

    init(windowID: LogcatWindowID) {
        self.windowID = windowID
        _logcatStore = State(initialValue: LogcatStore())
    }

    private var deviceName: String {
        guard deviceAvailability != .replaced else { return windowID.serial }
        return deviceStore.devices.first(where: { $0.serial == windowID.serial })?.displayName ?? windowID.serial
    }

    private var deviceAvailability: LogcatDeviceAvailability {
        LogcatDeviceAvailability(windowID, among: deviceStore.devices, sdk: deviceStore.resolvedSDK)
    }

    private func toggleColumnVisibility(_ column: LogcatTableColumn) {
        preferences.setLogcatColumnVisibility(
            !preferences.logcatTablePreferences.isVisible(column),
            for: column
        )
    }

    var body: some View {
        @Bindable var logcatStore = logcatStore

        VStack(spacing: 0) {
            LogcatContextBar(
                deviceName: deviceName,
                serial: windowID.serial,
                streamState: logcatStore.displayedStreamState,
                entryCount: logcatStore.displayedEntryCount
            )

            Divider()

            LogcatTableView(
                entryCount: logcatStore.displayedEntryCount,
                entryRevision: logcatStore.displayedEntryRevision,
                entryAt: logcatStore.displayedEntry(at:),
                followsLatest: logcatStore.isFollowing,
                showsOnlyCrashesAndExceptions: logcatStore.showsOnlyCrashesAndExceptions,
                showsProcessID: preferences.logcatTablePreferences.showsProcessID,
                showsThreadID: preferences.logcatTablePreferences.showsThreadID,
                showsApplicationID: preferences.logcatTablePreferences.showsApplicationID,
                showsTag: preferences.logcatTablePreferences.showsTag,
                columnOrder: preferences.logcatTablePreferences.orderedColumns,
                columnWidths: preferences.logcatTablePreferences.columnWidths,
                wrapsMessages: preferences.logcatTablePreferences.wrapsMessages,
                priorityColors: preferences.logcatColors,
                onUserScrollAwayFromLatest: logcatStore.userScrolledAwayFromLatest,
                onToggleColumnVisibility: toggleColumnVisibility,
                onColumnOrderChanged: { columns in
                    preferences.setLogcatColumnOrder(columns)
                },
                onColumnWidthsChanged: { widths in
                    preferences.setLogcatColumnWidths(widths)
                }
            )
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(
            minWidth: 700,
            maxWidth: .infinity,
            minHeight: 420,
            maxHeight: .infinity,
            alignment: .topLeading
        )
        .navigationTitle("Logcat")
        .searchable(
            text: $logcatStore.searchText,
            isPresented: $isSearchPresented,
            placement: .toolbar,
            prompt: "Search Logcat"
        )
        .focusedSceneValue(\.logcatSearchAction) {
            isSearchPresented = true
        }
        .onChange(of: deviceAvailability, initial: true) {
            logcatStore.updateDeviceAvailability(deviceAvailability)
        }
        .onDisappear {
            logcatStore.stop()
        }
        .toolbar {
            ToolbarItem(placement: .principal) {
                HStack(spacing: 8) {
                    ApplicationIDPicker(
                        applicationID: logcatStore.applicationID,
                        suggestions: logcatStore.loggedApplicationIDs,
                        onCommit: logcatStore.selectApplicationID
                    )
                    .frame(width: 220)

                    Divider()
                        .frame(height: 18)

                    MinimumLogLevelMenu(priority: $logcatStore.minimumPriority)
                }
                .controlSize(.small)
            }

            ToolbarItemGroup(placement: .automatic) {
                Toggle(isOn: $logcatStore.showsOnlyCrashesAndExceptions) {
                    Image(systemName: "exclamationmark.triangle.fill")
                }
                .toggleStyle(.button)
                .accessibilityLabel("Show Crashes and Exceptions")
                .accessibilityValue(
                    logcatStore.showsOnlyCrashesAndExceptions ? "On" : "Off"
                )
                .help("Show Crashes and Exceptions")

                Toggle("Wrap", isOn: Binding(
                    get: { preferences.logcatTablePreferences.wrapsMessages },
                    set: { wrapsMessages in
                        preferences.setLogcatMessageWrapping(wrapsMessages)
                    }
                ))
                    .toggleStyle(.button)
                    .accessibilityLabel("Wrap Logcat Messages")
                    .accessibilityValue(preferences.logcatTablePreferences.wrapsMessages ? "On" : "Off")
                    .help("Wrap long log messages")

                Button {
                    logcatStore.togglePause()
                } label: {
                    Image(systemName: logcatStore.isPaused ? "play.fill" : "pause.fill")
                }
                .accessibilityLabel(logcatStore.isPaused ? "Resume Logcat" : "Pause Logcat")
                .help(logcatStore.isPaused ? "Resume Logcat" : "Pause Logcat")

                Button {
                    logcatStore.clear()
                } label: {
                    Image(systemName: "trash")
                }
                .accessibilityLabel("Clear Logcat")
                .help("Clear Logcat")
            }

            ToolbarItem(placement: .primaryAction) {
                Button {
                    logcatStore.jumpToLatest()
                } label: {
                    Image(systemName: "arrow.down.to.line.compact")
                }
                .disabled(logcatStore.isFollowing)
                .accessibilityLabel("Jump to Latest")
                .help("Jump to Latest")
            }
        }
    }
}

private struct MinimumLogLevelMenu: View {
    @Binding var priority: LogcatPriority

    var body: some View {
        Menu {
            ForEach(LogcatPriority.allCases, id: \.self) { option in
                Button {
                    priority = option
                } label: {
                    if option == priority {
                        Label(option.displayName, systemImage: "checkmark")
                    } else {
                        Text(option.displayName)
                    }
                }
            }
        } label: {
            Text("Level: \(priority.displayName)")
        }
        .menuStyle(.borderedButton)
        .accessibilityLabel("Minimum Log Level")
        .accessibilityValue("\(priority.displayName) and above")
        .help("Show \(priority.displayName) log messages and above")
    }
}

private struct LogcatContextBar: View {
    let deviceName: String
    let serial: String
    let streamState: LogcatStreamState
    let entryCount: Int

    var body: some View {
        HStack(spacing: 10) {
            Label(deviceName, systemImage: "iphone")
                .font(.callout.weight(.semibold))
                .lineLimit(1)

            Text(serial)
                .font(.caption.monospaced())
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
                .lineLimit(1)

            Spacer(minLength: 12)

            LogcatStreamStatus(streamState: streamState)

            if entryCount > 0 {
                Text("\(entryCount.formatted()) entries")
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(.tertiary)
                    .accessibilityLabel("Visible Logcat entries")
                    .accessibilityValue(entryCount.formatted())
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 7)
    }
}

private struct LogcatStreamStatus: View {
    let streamState: LogcatStreamState

    var body: some View {
        Label(message, systemImage: symbolName)
            .font(.caption)
            .foregroundStyle(tint)
            .lineLimit(1)
            .accessibilityLabel("Logcat status")
            .accessibilityValue(message)
            .help(message)
    }

    private var symbolName: String {
        switch streamState {
        case .connecting:
            "arrow.triangle.2.circlepath"
        case .streaming:
            "dot.radiowaves.left.and.right"
        case .paused:
            "pause.circle"
        case .disconnected, .replaced:
            "iphone.slash"
        case .waitingForApplication:
            "hourglass"
        case .failed:
            "exclamationmark.triangle"
        case .stopped:
            "stop.circle"
        }
    }

    private var tint: Color {
        switch streamState {
        case .connecting:
            .secondary
        case .streaming:
            .green
        case .paused:
            .secondary
        case .disconnected, .replaced:
            .orange
        case .waitingForApplication:
            .secondary
        case .failed:
            .orange
        case .stopped:
            .secondary
        }
    }

    private var message: String {
        switch streamState {
        case .connecting:
            "Connecting to Logcat…"
        case .streaming:
            "Streaming Logcat"
        case .paused:
            "Logcat paused"
        case .disconnected:
            "Device disconnected. Waiting to reconnect."
        case .replaced:
            "Another device has this serial now."
        case .waitingForApplication(let applicationID, isInstalled: true):
            "Waiting for entries from \(applicationID)"
        case .waitingForApplication(let applicationID, isInstalled: false):
            "\(applicationID) is not installed. Waiting for it."
        case .failed(let message):
            message
        case .stopped:
            "Logcat stopped"
        }
    }
}
