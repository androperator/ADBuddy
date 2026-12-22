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
    private(set) var archive: AndroidPackageArchive?
    private(set) var isOpening = false
    private(set) var feedback: DroidSimFeedback?
    var isPresentingLauncher = false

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

    func presentLauncher() {
        guard let service = service() else {
            return
        }
        archive = nil
        isPresentingLauncher = true
        Task { [weak self] in
            let profiles = await service.profiles()
            self?.profiles = profiles
        }
    }

    func dismissLauncher() {
        guard !isOpening else {
            return
        }
        isPresentingLauncher = false
        archive = nil
    }

    func chooseArchive(at fileURL: URL) {
        guard fileURL.isFileURL,
              fileURL.pathExtension.caseInsensitiveCompare("apk") == .orderedSame,
              FileManager.default.isReadableFile(atPath: fileURL.path) else {
            showFeedback(.failure(.invalidArchive))
            return
        }
        archive = AndroidPackageArchive(fileURL: fileURL)
    }

    func open(profile: String, sdk: AndroidSDK?) async {
        guard !isOpening, let archive, let service = service() else {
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
        dismissLauncher()
        switch result {
        case .success:
            showFeedback(.openRequested(archive.displayName))
        case .failure(let failure):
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
