import ADBuddyCore
import Foundation
import Observation

/// Apps in DroidSim windows. `adbuddy` opens them, follows them until they close and stops them.
@MainActor
@Observable
final class DroidSimStore {
    private let droidSim: any DroidSimRunning
    /// The person closed these, so what their app says at the end is no news.
    @ObservationIgnored private var closedInstances = Set<String>()
    @ObservationIgnored private var feedbackTimer: Task<Void, Never>?
    private var stoppingInstances = Set<String>()

    private(set) var isAvailable = false
    private(set) var profiles = [DroidSimOpening.defaultProfile]
    private(set) var isOpening = false
    /// The app most recently opened from the install sheet.
    private(set) var opening: DroidSimOpening?
    private(set) var feedback: DroidSimFeedback?

    init(droidSim: any DroidSimRunning = CommandLineTool()) {
        self.droidSim = droidSim
    }

    func refreshAvailability() async {
        let isAvailable = await droidSim.isDroidSimAvailable()
        if self.isAvailable != isAvailable {
            self.isAvailable = isAvailable
        }
    }

    /// Keeps the ones it has if there is no answer.
    func loadProfiles() async {
        if case let .success(profiles) = await droidSim.droidSimProfiles(), !profiles.isEmpty {
            self.profiles = profiles
        }
    }

    func open(_ archive: AndroidPackageArchive, profile: String, sdk: AndroidSDK?) {
        guard !isOpening else {
            return
        }
        isOpening = true
        feedback = nil
        let opening = DroidSimOpening(profile: profile)
        self.opening = opening
        AppLogger.droidSim.info("Open App in DroidSim requested")
        Task {
            await follow(opening.id, of: archive, profile: profile, sdk: sdk)
        }
    }

    /// Until the window closes, so several of these can run at once.
    private func follow(
        _ id: DroidSimOpening.ID, of archive: AndroidPackageArchive, profile: String, sdk: AndroidSDK?
    ) async {
        var instance: String?
        let result = await droidSim.openInDroidSim(archive, profile: profile, sdk: sdk) { [self] event in
            switch event {
            case .opened(let opened):
                instance = opened
                closedInstances.remove(opened)
                update(id, .opened)
                showFeedback(.openRequested(archive.displayName))
            case .unlisted(let error):
                guard !isClosed(instance) else { return }
                AppLogger.droidSim.error("DroidSim app is not listed: \(error.message, privacy: .public)")
                showFeedback(.notListed(error))
            case .leftover(let error):
                AppLogger.droidSim.error("DroidSim app is still listed: \(error.message, privacy: .public)")
                showFeedback(.notStopped(error))
            }
        }
        let wasClosed = isClosed(instance)
        if let instance { closedInstances.remove(instance) }
        if instance == nil, opening?.id == id { isOpening = false }
        guard case let .failure(error) = result, !wasClosed else {
            return
        }
        AppLogger.droidSim.error("DroidSim app ended: \(error.message, privacy: .public)")
        update(id, .failed(error.message))
        showFeedback(.notOpened(error))
    }

    private func isClosed(_ instance: String?) -> Bool {
        instance.map(closedInstances.contains) ?? false
    }

    /// A later opening has the sheet by then.
    private func update(_ id: DroidSimOpening.ID, _ state: DroidSimOpening.State) {
        guard opening?.id == id else {
            return
        }
        isOpening = false
        opening?.state = state
    }

    func canStop(_ device: AndroidDevice) -> Bool {
        guard let instance = device.droidSimInstance else {
            return false
        }
        return !stoppingInstances.contains(instance)
    }

    func stop(_ device: AndroidDevice) async {
        guard let instance = device.droidSimInstance, stoppingInstances.insert(instance).inserted else {
            return
        }

        AppLogger.droidSim.info("Stop DroidSim app requested")
        closedInstances.insert(instance)
        let result = await droidSim.stopDroidSim(instance: instance)
        stoppingInstances.remove(instance)
        switch result {
        case .success:
            showFeedback(.stopped(device.displayName))
        case .failure(let error):
            closedInstances.remove(instance)
            AppLogger.droidSim.error("Could not stop DroidSim app: \(error.message, privacy: .public)")
            showFeedback(.notStopped(error))
        }
    }

    func clearFeedback(ifMatching feedback: DroidSimFeedback) {
        guard self.feedback == feedback else {
            return
        }
        self.feedback = nil
    }

    private func showFeedback(_ feedback: DroidSimFeedback) {
        self.feedback = feedback
        let timeout: Duration = feedback.isSuccess ? .seconds(4) : .seconds(30)

        feedbackTimer?.cancel()
        feedbackTimer = Task { [weak self] in
            guard (try? await Task.sleep(for: timeout)) != nil else { return }
            self?.clearFeedback(ifMatching: feedback)
        }
    }
}
