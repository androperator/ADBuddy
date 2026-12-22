import Foundation

/// Who holds an emulator, from `lease status` or a refusal's details.
///
/// Purposes and labels are written by other programs, so they are shortened to one line and shown as plain text.
public struct EmulatorLeaseHolder: Decodable, Equatable, Sendable {
    public let purpose: String?
    public let owner: String?
    public let expiresAt: Date?
    public let isStale: Bool

    public init(purpose: String?, owner: String?, expiresAt: Date?, isStale: Bool = false) {
        self.purpose = purpose.flatMap(Self.singleLine)
        self.owner = owner.flatMap(Self.singleLine)
        self.expiresAt = expiresAt
        self.isStale = isStale
    }

    private enum Key: String, CodingKey { case purpose, owner, expiresAt, staleReason }
    private struct Owner: Decodable { let label: String? }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Key.self)
        let expiry = try? values.decode(String.self, forKey: .expiresAt)
        self.init(
            purpose: try? values.decode(String.self, forKey: .purpose),
            owner: (try? values.decode(Owner.self, forKey: .owner))?.label,
            expiresAt: expiry.flatMap(Self.date),
            isStale: (try? values.decode(String.self, forKey: .staleReason)) != nil
        )
    }

    private static func singleLine(_ text: String) -> String? {
        let cleaned = String(text.unicodeScalars.map { scalar -> Character in
            // Controls and formatting characters, such as text-direction overrides, become spaces.
            switch scalar.properties.generalCategory {
            case .control, .format, .lineSeparator, .paragraphSeparator: " "
            default: Character(scalar)
            }
        }).split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return cleaned.isEmpty ? nil : cleaned.count > 80 ? String(cleaned.prefix(79)) + "…" : cleaned
    }

    private static func date(_ text: String) -> Date? {
        (try? Date(text, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)))
            ?? (try? Date(text, strategy: .iso8601))
    }

    var task: String {
        switch (purpose, owner) {
        case let (purpose?, owner?): "“\(purpose)” (\(owner))"
        case let (purpose?, nil): "“\(purpose)”"
        case let (nil, owner): owner ?? "another task"
        }
    }

    func expiry(now: Date) -> String? {
        expiresAt?.formatted(date: Calendar.current.isDate(expiresAt ?? now, inSameDayAs: now) ? .omitted : .abbreviated, time: .shortened)
    }

    public func description(now: Date = Date()) -> String {
        guard let expiresAt, let time = expiry(now: now) else { return task }
        return expiresAt > now ? "\(task) until \(time)" : "\(task), expired \(time)"
    }
}

/// One emulator's lease state.
public struct EmulatorLeaseState: Equatable, Sendable {
    public enum Status: Equatable, Sendable { case leased, stale, leftover, damaged }
    public let status: Status
    public let holder: EmulatorLeaseHolder?

    public init(status: Status, holder: EmulatorLeaseHolder?) {
        self.status = status
        self.holder = holder
    }

    /// A lease can expire between two readings of the records.
    public func resolved(at now: Date) -> EmulatorLeaseState {
        guard status == .leased, let expiresAt = holder?.expiresAt, expiresAt <= now else { return self }
        return EmulatorLeaseState(status: .stale, holder: holder)
    }

    /// The time comes first, so that a long task name cannot push it out of a narrow row.
    public func label(now: Date = Date()) -> String {
        let task = holder?.task ?? "another task"
        return switch status {
        case .leased: "In use\(holder?.expiry(now: now).map { " until \($0)" } ?? "") by \(task)"
        case .stale: "Left leased by \(task)"
        case .leftover: "Blocked by an unfinished start or change"
        case .damaged: "Blocked by a damaged lease record"
        }
    }

    /// A live lease is never cleared from ADBuddy, and the helper cannot clear a damaged record.
    public var canClear: Bool { status == .stale || status == .leftover }
}

/// What stopped an action, in words for people. The helper's own text and hints are written for commands.
///
/// These say only what happened. `EmulatorStore` adds the way to clear a leftover, where ADBuddy offers one.
public enum EmulatorLeaseMessage {
    /// Only a person may end another task or remove its record. An agent acts on whatever it is told.
    public enum Audience: Sendable { case person, agent }

    public static func text(
        code: String?, message: String = "", details: EmulatorHelperErrorDetails, for audience: Audience = .person
    ) -> String? {
        let name = details.avd ?? (details.phone == nil ? "This emulator" : "This phone")
        let holder = details.holder?.description() ?? "another task"
        switch code {
        case "LEASE_HELD":
            if details.holder?.isStale == true {
                return "\(name) was left leased by \(holder).\(audience == .agent ? " \(agentAdvice)" : "")"
            }
            return "\(name) is in use by \(holder). \(audience == .agent ? agentAdvice : "Wait for that task to finish, or stop it, then try again.")"
        case "LEASE_CORRUPT_RECORD":
            return "A lease record is damaged, so ADBuddy cannot tell whether \(details.avd ?? "this device") is in use.\(audience == .agent ? " Use another device, and report this file to the user without changing it: \(details.file ?? "unknown")" : deletionAdvice(details))"
        case "LEASE_RESERVED":
            return "\(name) is blocked by a start or change that has not finished."
        case "LEASE_CONFLICTING_RECORDS":
            return "\(name) has more than one lease record, so ADBuddy cannot tell whether it is in use."
        case "LEASE_MAINTENANCE":
            return "Emulators are paused for maintenance on this Mac. Try again when it is over."
        case "LEASE_LOCK_TIMEOUT":
            return "Another program is changing emulators on this Mac. Try again in a moment."
        case "LEASE_NOT_GONE" where details.name != nil, "LEASE_COMMAND_TIMEOUT" where details.name != nil:
            // Only creating and deleting report a name.
            let output = details.stderr?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return "Creating or deleting \(details.name ?? "the emulator") did not finish cleanly, so its files may be incomplete.\(output.isEmpty ? "" : "\n\n\(output.suffix(800))")"
        case "LEASE_NOT_GONE":
            return "ADBuddy could not confirm that \(details.avd ?? "the emulator") has stopped. \(audience == .agent ? "Leave it alone and use another emulator." : "Check its window, then try again.")"
        case "LEASE_ENDPOINT_MISMATCH":
            return "\(name) was started through another ADB server, so ADBuddy cannot check or change it."
        case "ADB_QUERY_FAILED":
            // Every emulator is identified before any is changed, so another one can be the cause.
            return details.serial.map { "\($0) did not answer, so ADBuddy cannot tell which emulators are in use.\n\n\(message)" }
        case "LEASE_HELPER_UNAVAILABLE":
            return "The emulator helper could not run, so ADBuddy cannot tell whether another task is using this device. Reinstall ADBuddy, or clear the helper override in Settings → Emulators."
        case "EMULATOR_UNKNOWN_AVD":
            return "This emulator is not one of this Mac’s virtual devices. \(audience == .agent ? "Leave it alone and use another device." : "Close it from its own window.")"
        case "EMULATOR_ALREADY_RUNNING" where audience == .agent:
            return "\(name) already runs\(details.serial.map { " as \($0)" } ?? ""), so it was left as it is. Someone may be using it: use it only if you started it, and otherwise use another emulator."
        case "EMULATOR_NOT_RESPONDING" where audience == .agent:
            return "\(name) was already running but is not responding, so this call did not start it. Someone may be using it: leave it alone and use another emulator."
        case "PHONE_ON_HOLD":
            return "This phone is on hold for its owner."
        case "EMULATOR_BOOT_TIMEOUT":
            return "\(name) is taking a long time to start. \(audience == .agent ? "It may still finish: check list_emulators in a minute." : "Check its window; it appears as running when it is ready.")"
        case "EMULATOR_START_FAILED" where details.recover:
            return "\(name) did not finish starting, and may still be running.\(audience == .agent ? " Use another emulator." : " Check its window.")"
        default:
            return nil
        }
    }

    private static let agentAdvice = "Use another emulator, or wait until this one is free. Do not stop it."

    /// Why a leftover could not be cleared.
    static func clearingText(name: String, error: EmulatorCreationError) -> String {
        let result = "\(name)’s lease was not cleared."
        switch error.code {
        case "LEASE_HELD":
            return "\(result) It is still in use."
        case "LEASE_RESERVED":
            return "\(result) Another program is still starting or changing the emulator. Try again in a few minutes."
        case "LEASE_NOT_GONE":
            return "\(result) ADBuddy could not confirm that the emulator has stopped. Close its window, then try again."
        case "LEASE_CORRUPT_RECORD":
            return "A damaged lease record still blocks \(name), and ADBuddy cannot clear it.\(deletionAdvice(error.details))"
        case "LEASE_CONFLICTING_RECORDS":
            return "\(name) still has more than one lease record. At least one is in use, damaged, or belongs to an emulator that has not stopped."
        default:
            return "\(result) \(error.message)"
        }
    }

    /// Names only the damaged file itself, never the folder that holds every task's lease.
    private static func deletionAdvice(_ details: EmulatorHelperErrorDetails) -> String {
        details.file.map { " If no task is using it, delete this file, then try again:\n\n\($0)" } ?? ""
    }
}

extension EmulatorCreationError {
    /// The same failure, worded for a coding agent.
    public var agentMessage: String {
        EmulatorLeaseMessage.text(code: code, message: message, details: details, for: .agent) ?? message
    }

    /// The helper may be able to clear what blocked this action. It still refuses to clear a live lease.
    public var offersClear: Bool {
        details.recover || details.holder?.isStale == true
            || code == "LEASE_RESERVED" || code == "LEASE_CONFLICTING_RECORDS"
    }
}

/// Decides whether starts and stops go through the lease helper, and how to reach it.
public struct EmulatorLeaseControl: Sendable {
    public typealias MakeClient = @Sendable (AndroidSDK) throws -> EmulatorHelperClient
    /// The folder that holds the shared lease records, or nil where leases do not apply.
    public let root: URL?
    private let makeClient: MakeClient

    public init(root: URL?, makeClient: @escaping MakeClient) {
        self.root = root
        self.makeClient = makeClient
    }

    public static let system = EmulatorLeaseControl(root: isAppleSilicon ? leaseRoot : nil) { sdk in
        EmulatorHelperClient(invocation: try .resolve(
            configuration: ADBuddySharedPreferences.emulatorHelperConfiguration(), sdk: sdk
        ))
    }

    /// Nil when the SDK tools can be used directly. Until some tool has used leases on this Mac, nothing
    /// can hold an emulator, and starting one keeps working without Node.js.
    public func service(sdk: AndroidSDK) throws -> GuardedEmulatorService? {
        guard let root, FileManager.default.fileExists(atPath: root.appendingPathComponent("fleet.lock").path) else {
            return nil
        }
        return GuardedEmulatorService(client: try client(sdk: sdk))
    }

    /// The helper itself, for operations that always go through it, such as deletion.
    public func client(sdk: AndroidSDK) throws -> EmulatorHelperClient { try makeClient(sdk) }

    /// Changes whenever a lease record is added, removed or rewritten.
    public func recordsFingerprint() -> [String: Date] {
        guard let root, let files = try? FileManager.default.contentsOfDirectory(
            at: root.appendingPathComponent("leases"), includingPropertiesForKeys: [.contentModificationDateKey]
        ) else { return [:] }
        return files.reduce(into: [:]) { result, file in
            result[file.lastPathComponent] = (try? file.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate ?? .distantPast
        }
    }

    /// The account's home folder, as the helper resolves it, whatever HOME says.
    public static var leaseRoot: URL {
        let home = getpwuid(getuid())?.pointee.pw_dir.map { String(cString: $0) } ?? NSHomeDirectory()
        return URL(fileURLWithPath: home).appendingPathComponent(".androperator/devices", isDirectory: true)
    }

    /// True for an Intel build of ADBuddy under Rosetta too.
    public static let isAppleSilicon: Bool = {
        var value: Int32 = 0
        var size = MemoryLayout<Int32>.size
        return sysctlbyname("hw.optional.arm64", &value, &size, nil, 0) == 0 && value == 1
    }()
}

/// Starts, stops and clears emulators through the helper, which decides under the shared lock.
public struct GuardedEmulatorService: Sendable {
    public struct Started: Decodable, Equatable, Sendable {
        public let avdName: String
        public let serial: String
        public let started: Bool
    }

    private let client: EmulatorHelperClient

    public init(client: EmulatorHelperClient) {
        self.client = client
    }

    /// Waits until the emulator has booted. An emulator that already runs is a success for a quick boot only:
    /// the helper leaves it as it is, so nothing was wiped or cold booted.
    public func start(name: String, mode: AndroidEmulatorStartMode, emulatorPath: String? = nil) async throws -> Started {
        let client = emulatorPath.map(client.replacingEmulator) ?? client
        try await client.check(capabilities: ["lease"])
        let argument = switch mode {
        case .quickBoot: "quick"
        case .coldBoot: "cold"
        case .wipeData: "wipe"
        }
        let result: Started
        do {
            result = try await client.call(["start", name, "--mode", argument])
        } catch let error as EmulatorCreationError where error.code == "EMULATOR_BOOT_TIMEOUT" {
            var details = error.details
            details.avd = name
            // The helper reports a log only for an emulator that this call launched.
            guard details.log == nil else {
                throw EmulatorCreationError(
                    EmulatorLeaseMessage.text(code: error.code, details: details) ?? error.message, code: error.code, details: details
                )
            }
            let missed = switch mode {
            case .quickBoot: "ADBuddy did not start it"
            case .coldBoot: "it was not cold booted"
            case .wipeData: "its data was not wiped"
            }
            throw EmulatorCreationError(
                "\(name) was already running but is not responding, so \(missed). Close it from its own window, then try again.",
                kind: .alreadyRunning, code: "EMULATOR_NOT_RESPONDING", details: details
            )
        }
        guard result.started || mode == .quickBoot else {
            var details = EmulatorHelperErrorDetails(avd: name)
            details.serial = result.serial
            throw EmulatorCreationError(
                mode == .wipeData
                    ? "\(name) was already running, so its data was not wiped. Stop it, then try again."
                    : "\(name) was already running, so it was not cold booted. Stop it, then try again.",
                kind: .alreadyRunning, code: "EMULATOR_ALREADY_RUNNING", details: details
            )
        }
        return result
    }

    public func stop(serial: String) async throws {
        struct Stopped: Decodable, Sendable { let stopped: Bool }
        try await client.check(capabilities: ["lease"])
        let _: Stopped = try await client.call(["stop", "--serial", serial])
    }

    /// Ends whatever an expired lease or unfinished start left behind. The helper refuses a live lease.
    public func clearLeftovers(name: String) async throws {
        struct Recovered: Decodable, Sendable { let recovered: Bool }
        try await client.check(capabilities: ["lease"])
        do {
            let _: Recovered = try await client.call(["lease", "recover", "--avd", name])
        } catch let error as EmulatorCreationError {
            if error.code == "LEASE_NOT_FOUND" { return }
            throw EmulatorCreationError(EmulatorLeaseMessage.clearingText(name: name, error: error), code: error.code, details: error.details)
        }
    }

    public struct LeaseReading: Equatable, Sendable {
        public var states: [String: EmulatorLeaseState] = [:]
        /// Emulators with a start or change that has not finished. It may be progressing, so it has no state.
        public var unfinished: Set<String> = []

        public init() {}
    }

    public func readLeases() async throws -> LeaseReading {
        try await client.check(capabilities: ["lease"])
        let status: Status = try await client.call(["lease", "status"])
        return status.avds.reduce(into: LeaseReading()) { reading, avd in
            for name in [avd.name] + avd.aliases {
                if let state = avd.leaseState {
                    reading.states[name] = state
                } else if avd.state == "reserved" || avd.state == "stopping" {
                    reading.unfinished.insert(name)
                }
            }
        }
    }

    private struct Status: Decodable, Sendable {
        struct Device: Decodable, Sendable {
            struct Record: Decodable, Sendable { let recordState: String? }
            let name: String
            let aliases: [String]
            let state: String
            let holder: EmulatorLeaseHolder?
            let record: Record?
            let recordFiles: [String]

            private enum Key: String, CodingKey { case name, aliases, state, holder, recordFiles }
            init(from decoder: Decoder) throws {
                let values = try decoder.container(keyedBy: Key.self)
                name = try values.decode(String.self, forKey: .name)
                aliases = try values.decode([String].self, forKey: .aliases)
                state = try values.decode(String.self, forKey: .state)
                holder = try? values.decode(EmulatorLeaseHolder.self, forKey: .holder)
                record = try? values.decode(Record.self, forKey: .holder)
                recordFiles = (try? values.decode([String].self, forKey: .recordFiles)) ?? []
            }

            var leaseState: EmulatorLeaseState? {
                switch state {
                case "leased": EmulatorLeaseState(status: .leased, holder: holder)
                case "stale": EmulatorLeaseState(status: .stale, holder: holder)
                case "stopping" where holder?.isStale == true: EmulatorLeaseState(status: .stale, holder: holder)
                // A start in progress is reserved too; only one that failed is certainly left over.
                case "reserved" where record?.recordState == "failed": EmulatorLeaseState(status: .leftover, holder: nil)
                // The helper can clear all but the damaged and live ones among several records.
                case "corrupt" where recordFiles.count > 1: EmulatorLeaseState(status: .leftover, holder: nil)
                case "corrupt": EmulatorLeaseState(status: .damaged, holder: nil)
                default: nil
                }
            }
        }
        let avds: [Device]
    }
}

private extension EmulatorHelperClient {
    /// The same helper, launching another copy of the emulator, such as one with a customized name.
    func replacingEmulator(path: String) -> EmulatorHelperClient {
        var environment = invocation.environment
        environment["EMULATOR_PATH"] = path
        return replacing(EmulatorHelperInvocation(
            node: invocation.node, script: invocation.script,
            environment: environment, usesBundledHelper: invocation.usesBundledHelper
        ))
    }
}
