import Foundation
import Observation

@MainActor
@Observable
final class DroidSimStore {
    private let locator: DroidSimLocator
    private let buildToolsLocator: AndroidBuildToolsLocator
    private let makeService: (String) -> DroidSimService
    /// Instances opened here, until their app and ADB endpoint are both gone.
    private var openInstances = Set<String>()
    private var stoppingInstances = Set<String>()

    private(set) var isAvailable = false
    private(set) var profiles = [DroidSimService.defaultProfile]
    private(set) var isOpening = false
    /// The app most recently opened from the install sheet.
    private(set) var opening: DroidSimOpening?
    private(set) var feedback: DroidSimFeedback?

    init(
        locator: DroidSimLocator = DroidSimLocator(),
        buildToolsLocator: AndroidBuildToolsLocator = AndroidBuildToolsLocator(),
        makeService: @escaping (String) -> DroidSimService = { DroidSimService(commandLinePath: $0) }
    ) {
        self.locator = locator
        self.buildToolsLocator = buildToolsLocator
        self.makeService = makeService
        refreshAvailability()
    }

    func refreshAvailability() {
        let isAvailable = locator.commandLinePath() != nil
        if self.isAvailable != isAvailable {
            self.isAvailable = isAvailable
        }
    }

    func loadProfiles() async {
        guard let commandLinePath = locator.commandLinePath() else {
            return
        }
        profiles = await makeService(commandLinePath).profiles()
    }

    func open(_ archive: AndroidPackageArchive, profile: String, sdk: AndroidSDK?) async {
        guard !isOpening else {
            return
        }
        opening = DroidSimOpening(profile: profile)
        guard let service = service() else {
            opening?.state = .failed(DroidSimFailure.unavailable.detail)
            return
        }

        isOpening = true
        feedback = nil
        AppLogger.droidSim.info("Open App in DroidSim requested")
        let instance = await service.instanceName(
            for: archive,
            profile: profile,
            aapt2Path: sdk.flatMap(buildToolsLocator.aapt2Path)
        )
        opening?.instance = instance

        let result: DroidSimResult
        if openInstances.insert(instance).inserted {
            result = await service.open(
                archive,
                profile: profile,
                instance: instance,
                onAppExit: { [weak self] failure in
                    Task { await self?.finish(instance, failure: failure, service: service) }
                },
                onEndpointFailure: { [weak self] failure in
                    Task { await self?.reportEndpointFailure(failure, instance: instance) }
                }
            )
            switch result {
            case .success, .failure(.notListed):
                // The app is starting, so its exit releases the instance.
                break
            case .failure:
                openInstances.remove(instance)
            }
        } else {
            result = .failure(.alreadyOpen)
        }

        isOpening = false
        switch result {
        case .success:
            // The app can already have exited with a failure of its own.
            if opening?.state == .opening {
                opening?.state = .opened
                showFeedback(.openRequested(archive.displayName))
            }
        case .failure(let failure):
            opening?.state = .failed(failure.detail)
            showFeedback(.failure(failure))
        }
    }

    func canStop(_ device: AndroidDevice) -> Bool {
        guard let instance = device.droidSimInstance else {
            return false
        }
        return !stoppingInstances.contains(instance)
    }

    func stop(_ device: AndroidDevice) async {
        guard let instance = device.droidSimInstance,
              let service = service(),
              stoppingInstances.insert(instance).inserted else {
            return
        }

        AppLogger.droidSim.info("Stop DroidSim app requested")
        let result = await service.stop(instance: instance)
        stoppingInstances.remove(instance)
        switch result {
        case .success:
            showFeedback(.stopped(device.displayName))
        case .failure(let failure):
            showFeedback(.failure(failure))
        }
    }

    func clearFeedback(ifMatching feedback: DroidSimFeedback) {
        guard self.feedback == feedback else {
            return
        }
        self.feedback = nil
    }

    private func finish(_ instance: String, failure: DroidSimFailure?, service: DroidSimService) async {
        await service.stopEndpoint(of: instance)
        openInstances.remove(instance)
        if let failure, !stoppingInstances.contains(instance) {
            AppLogger.droidSim.error("DroidSim app exited: \(failure.detail, privacy: .public)")
            if opening?.instance == instance {
                opening?.state = .failed(failure.detail)
            }
            showFeedback(.failure(failure))
        }
    }

    private func reportEndpointFailure(_ failure: DroidSimFailure, instance: String) {
        guard openInstances.contains(instance), !stoppingInstances.contains(instance) else {
            return
        }
        showFeedback(.failure(failure))
    }

    private func service() -> DroidSimService? {
        refreshAvailability()
        guard let commandLinePath = locator.commandLinePath() else {
            showFeedback(.failure(.unavailable))
            return nil
        }
        return makeService(commandLinePath)
    }

    private func showFeedback(_ feedback: DroidSimFeedback) {
        self.feedback = feedback
        let timeout: Duration = feedback.isSuccess ? .seconds(4) : .seconds(8)

        Task { [weak self] in
            try? await Task.sleep(for: timeout)
            self?.clearFeedback(ifMatching: feedback)
        }
    }
}
