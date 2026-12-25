import Foundation
import Observation

enum LogcatStreamState: Equatable, Sendable {
    case connecting
    case streaming
    case paused
    case disconnected
    /// Another device has the serial.
    case replaced
    case waitingForApplication(String, isInstalled: Bool)
    case failed(String)
    case stopped
}

/// What one Logcat window shows. `adbuddy` follows the device, also when it is away for a while.
@MainActor
@Observable
final class LogcatStore {
    static let retentionLimit = 50_000
    private static let retentionTrimBatchSize = 500
    private let source: any LogcatFollowing
    private let retryDelay: Duration
    private var availability = LogcatDeviceAvailability.unavailable
    private var command: Task<Void, Never>?
    /// The wait before the next command, after one that failed.
    private var retry: Task<Void, Never>?
    /// What a command that was replaced still says does not count.
    private var generation = 0
    /// What the last command was started with.
    private var followed: (device: AndroidDevice, sdk: AndroidSDK)?
    private var lastEntryID: UInt64 = 0
    private var knownApplicationIDs: Set<String> = []
    private var pausedEntries: [LogcatEntry]?
    private var followedLatestBeforePausing = true

    private(set) var entries: [LogcatEntry] = []
    private(set) var visibleEntries: [LogcatEntry] = []
    private(set) var displayedEntryRevision: UInt64 = 0
    private(set) var streamState: LogcatStreamState = .connecting
    private(set) var applicationID: String?
    /// All that had entries since the window was opened.
    private(set) var loggedApplicationIDs: [String] = []
    private(set) var isFollowing = true
    private(set) var isPaused = false
    var searchText = "" {
        didSet {
            guard oldValue != searchText else {
                return
            }
            rebuildVisibleEntries()
        }
    }
    var minimumPriority: LogcatPriority = .debug {
        didSet {
            guard oldValue != minimumPriority else {
                return
            }
            rebuildVisibleEntries()
        }
    }
    var showsOnlyCrashesAndExceptions = false {
        didSet {
            guard oldValue != showsOnlyCrashesAndExceptions else {
                return
            }
            rebuildVisibleEntries()
        }
    }

    var displayedEntries: [LogcatEntry] {
        pausedEntries ?? visibleEntries
    }

    var displayedEntryCount: Int {
        pausedEntries?.count ?? visibleEntries.count
    }

    func displayedEntry(at index: Int) -> LogcatEntry? {
        let displayedEntries = pausedEntries ?? visibleEntries
        guard displayedEntries.indices.contains(index) else {
            return nil
        }
        return displayedEntries[index]
    }

    var displayedStreamState: LogcatStreamState {
        guard isPaused else {
            return streamState
        }

        switch streamState {
        case .disconnected, .replaced, .failed:
            return streamState
        default:
            return .paused
        }
    }

    init(source: any LogcatFollowing = CommandLineTool(), retryDelay: Duration = .seconds(5)) {
        self.source = source
        self.retryDelay = retryDelay
    }

    func updateDeviceAvailability(_ new: LogcatDeviceAvailability) {
        guard streamState != .stopped else { return }
        availability = new
        guard case let .usable(device, sdk) = new else {
            // A running command says itself when it has lost the device, and goes on once it is back.
            if command == nil || new == .replaced { waitForDevice() }
            return
        }
        // A command follows its device to a new connection by itself, unless it has given up.
        if let followed, followed.sdk == sdk, command != nil || followed.device.transportID == device.transportID {
            return
        }
        follow()
    }

    func stop() {
        end()
        streamState = .stopped
    }

    func selectApplicationID(_ enteredApplicationID: String) {
        let normalizedApplicationID = enteredApplicationID.trimmingCharacters(in: .whitespacesAndNewlines)
        let newApplicationID = normalizedApplicationID.isEmpty ? nil : normalizedApplicationID
        guard applicationID != newApplicationID else {
            return
        }

        applicationID = newApplicationID
        clear()
        guard streamState != .stopped else { return }
        if case .usable = availability { follow() } else { waitForDevice() }
    }

    func userScrolledAwayFromLatest() {
        isFollowing = false
    }

    func jumpToLatest() {
        isFollowing = true
    }

    func togglePause() {
        if isPaused {
            isPaused = false
            pausedEntries = nil
            isFollowing = followedLatestBeforePausing
            markDisplayedEntriesChanged()
        } else {
            followedLatestBeforePausing = isFollowing
            pausedEntries = visibleEntries
            isPaused = true
        }
    }

    func clear() {
        entries.removeAll(keepingCapacity: true)
        visibleEntries.removeAll(keepingCapacity: true)
        pausedEntries = isPaused ? [] : nil
        markDisplayedEntriesChanged()
    }

    private func end() {
        generation += 1
        command?.cancel()
        command = nil
        retry?.cancel()
        retry = nil
    }

    private func waitForDevice() {
        end()
        followed = nil
        streamState = availability == .replaced ? .replaced : .disconnected
    }

    private func follow() {
        guard case let .usable(device, sdk) = availability else { return }
        end()
        followed = (device, sdk)
        streamState = .connecting
        let (source, package, generation) = (source, applicationID, generation)
        var hasConnected = false
        command = Task { [weak self] in
            let failure = await source.followLogcat(of: device, sdk: sdk, package: package) { [weak self] event in
                guard let self, self.generation == generation else { return }
                if case .connected = event, !hasConnected {
                    hasConnected = true
                    // It begins with the past again.
                    self.removeEntries()
                }
                self.receive(event)
            }
            guard let self, self.generation == generation else { return }
            self.handleFailure(failure)
        }
    }

    private func receive(_ event: LogcatEvent) {
        switch event {
        case .connected(let isInstalled):
            streamState = applicationID.map { .waitingForApplication($0, isInstalled: isInstalled != false) } ?? .streaming
        case .entries(let new):
            append(new)
            if !new.allSatisfy(\.isGap) { streamState = .streaming }
        case .disconnected:
            streamState = .disconnected
        }
    }

    private func handleFailure(_ failure: CommandLineToolError) {
        AppLogger.logcat.error("Logcat ended: \(failure.code ?? "no answer", privacy: .public)")
        command = nil
        guard case let .usable(device, _) = availability else {
            waitForDevice()
            return
        }
        if failure.code == "DEVICE_REPLACED" {
            // The app may have heard of a new connection before. Otherwise it waits for one.
            if device.transportID != followed?.device.transportID {
                follow()
            } else {
                streamState = .replaced
            }
            return
        }
        streamState = .failed(failure.message)
        let delay = retryDelay
        retry = Task { [weak self] in
            try? await Task.sleep(for: delay)
            guard !Task.isCancelled else { return }
            self?.follow()
        }
    }

    private func append(_ newEntries: [LogcatEntry]) {
        let numbered = newEntries.map { entry in
            lastEntryID += 1
            var entry = entry
            entry.id = lastEntryID
            return entry
        }
        let applicationIDs = Set(numbered.compactMap(\.applicationID))
        if !applicationIDs.isSubset(of: knownApplicationIDs) {
            knownApplicationIDs.formUnion(applicationIDs)
            loggedApplicationIDs = knownApplicationIDs.sorted()
        }

        entries.append(contentsOf: numbered)
        let newlyVisibleEntries = numbered.filter(matchesVisibleFilters)
        visibleEntries.append(contentsOf: newlyVisibleEntries)
        var hasChanged = !newlyVisibleEntries.isEmpty

        let overflow = entries.count - Self.retentionLimit
        if overflow > 0 {
            entries.removeFirst(min(max(overflow, Self.retentionTrimBatchSize), entries.count))
            let firstID = entries.first?.id ?? .max
            let removed = visibleEntries.prefix { $0.id < firstID }.count
            visibleEntries.removeFirst(removed)
            hasChanged = hasChanged || removed > 0
        }
        if hasChanged, !isPaused {
            markDisplayedEntriesChanged()
        }
    }

    private func removeEntries() {
        entries.removeAll()
        visibleEntries.removeAll()
        if !isPaused {
            markDisplayedEntriesChanged()
        }
    }

    private func rebuildVisibleEntries() {
        visibleEntries = entries.filter(matchesVisibleFilters)
        guard !isPaused else {
            return
        }
        markDisplayedEntriesChanged()
    }

    private func matchesVisibleFilters(_ entry: LogcatEntry) -> Bool {
        // Whoever filters should know as well that something may be missing.
        guard !entry.isGap else {
            return true
        }
        guard entry.priority.severity >= minimumPriority.severity,
              !showsOnlyCrashesAndExceptions || LogcatCrashFilter.includes(entry) else {
            return false
        }

        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else {
            return true
        }

        return entry.tag.localizedCaseInsensitiveContains(query) ||
            entry.message.localizedCaseInsensitiveContains(query)
    }

    private func markDisplayedEntriesChanged() {
        displayedEntryRevision &+= 1
    }
}
