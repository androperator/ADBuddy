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

    public func description(now: Date = Date()) -> String {
        let task = purpose.map { "“\($0)”" } ?? owner ?? "another task"
        guard let expiresAt else { return task }
        let time = expiresAt.formatted(date: Calendar.current.isDate(expiresAt, inSameDayAs: now) ? .omitted : .abbreviated, time: .shortened)
        return expiresAt > now ? "\(task) until \(time)" : "\(task), expired \(time)"
    }
}

/// One emulator's lease state.
public struct EmulatorLeaseState: Equatable, Sendable {
    public enum Status: Equatable, Sendable { case leased, stale, leftover }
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

    public func label(now: Date = Date()) -> String {
        switch status {
        case .leased: "In use by \(holder?.description(now: now) ?? "another task")"
        case .stale: "Left leased by \(holder?.description(now: now) ?? "another task")"
        case .leftover: "Blocked by an unfinished start or change"
        }
    }

    /// A live lease is never cleared from ADBuddy.
    public var canClear: Bool { status != .leased }
}

/// Messages for people. The helper's own text and hints are written for agents and commands.
public enum EmulatorLeaseMessage {
    public static func text(code: String?, details: EmulatorHelperErrorDetails) -> String? {
        let name = details.avd ?? "This emulator"
        switch code {
        case "LEASE_HELD":
            if details.holder?.isStale == true {
                return "\(name) was left leased by \(details.holder?.description() ?? "another task"). If that task has finished, choose Clear Leftover Lease in ADBuddy, then try again."
            }
            return "\(name) is in use by \(details.holder?.description() ?? "another task"). Wait for that task to finish, or stop it, then try again."
        case "LEASE_RESERVED", "LEASE_CONFLICTING_RECORDS", "LEASE_CORRUPT_RECORD":
            return "\(name) is blocked by a start or change that another program has not finished. If nothing is working on it, choose Clear Leftover Lease in ADBuddy, then try again."
        case "LEASE_MAINTENANCE":
            return "Emulators are paused for maintenance on this Mac. Try again when it is over."
        case "LEASE_LOCK_TIMEOUT":
            return "Another program is changing emulators on this Mac. Try again in a moment."
        case "LEASE_NOT_GONE":
            return "ADBuddy could not confirm that \(details.avd ?? "the emulator") has stopped. Check its window, then try again."
        case "LEASE_HELPER_UNAVAILABLE":
            return "The emulator helper could not run, so ADBuddy cannot tell whether another task is using this emulator. Reinstall ADBuddy, or clear the helper override in Settings → Emulators."
        case "EMULATOR_UNKNOWN_AVD":
            return "This emulator is not one of this Mac’s virtual devices. Close it from its own window."
        case "PHONE_ON_HOLD":
            return "This phone is on hold for its owner."
        case "EMULATOR_BOOT_TIMEOUT":
            return "\(name) is taking a long time to start. Check its window; it appears as running when it is ready."
        default:
            return nil
        }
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
        return GuardedEmulatorService(client: try makeClient(sdk))
    }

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

    /// Waits until the emulator has booted. An emulator that already runs is a success.
    public func start(name: String, mode: AndroidEmulatorStartMode, emulatorPath: String? = nil) async throws -> Started {
        let client = emulatorPath.map(client.replacingEmulator) ?? client
        try await client.check(capabilities: ["lease"])
        let argument = switch mode {
        case .quickBoot: "quick"
        case .coldBoot: "cold"
        case .wipeData: "wipe"
        }
        return try await client.call(["start", name, "--mode", argument])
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
        let _: Recovered = try await client.call(["lease", "recover", "--avd", name])
    }

    public func leaseStates() async throws -> [String: EmulatorLeaseState] {
        try await client.check(capabilities: ["lease"])
        let status: Status = try await client.call(["lease", "status"])
        return status.avds.reduce(into: [:]) { states, avd in
            guard let state = avd.leaseState else { return }
            for name in [avd.name] + avd.aliases { states[name] = state }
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

            private enum Key: String, CodingKey { case name, aliases, state, holder }
            init(from decoder: Decoder) throws {
                let values = try decoder.container(keyedBy: Key.self)
                name = try values.decode(String.self, forKey: .name)
                aliases = try values.decode([String].self, forKey: .aliases)
                state = try values.decode(String.self, forKey: .state)
                holder = try? values.decode(EmulatorLeaseHolder.self, forKey: .holder)
                record = try? values.decode(Record.self, forKey: .holder)
            }

            var leaseState: EmulatorLeaseState? {
                switch state {
                case "leased": EmulatorLeaseState(status: .leased, holder: holder)
                case "stale": EmulatorLeaseState(status: .stale, holder: holder)
                // A start in progress is reserved too; only one that failed is left over.
                case "reserved" where record?.recordState == "failed", "corrupt": EmulatorLeaseState(status: .leftover, holder: nil)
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
