import Foundation

/// Who holds an emulator, from its lease or a refusal's details.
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

/// Who has an emulator, as the lease records say.
public struct EmulatorLease: Decodable, Equatable, Sendable {
    public enum State: String, Decodable, Sendable { case leased, stale, reserved, stopping, corrupt }
    public let state: State
    /// Nil if the record is not a lease or cannot be read.
    public let holder: EmulatorLeaseHolder?
    /// Whether clearing it can work. It is still refused if the emulator turns out to be in use.
    public let recoverable: Bool
    public let recordFiles: [String]

    public init(state: State, holder: EmulatorLeaseHolder? = nil, recoverable: Bool = false, recordFiles: [String] = []) {
        self.state = state
        self.holder = holder
        self.recoverable = recoverable
        self.recordFiles = recordFiles
    }

    /// Someone starts, stops or changes it right now.
    public var isUnderway: Bool { !recoverable && (state == .reserved || state == .stopping) }

    /// The time comes first, so that a long task name cannot push it out of a narrow row.
    public func label(now: Date = Date()) -> String {
        let task = holder?.task ?? "another task"
        return switch state {
        case .leased: "In use\(holder?.expiry(now: now).map { " until \($0)" } ?? "") by \(task)"
        case .stale: "Left leased by \(task)"
        case .reserved where recoverable: "Blocked by an unfinished start or change"
        case .reserved: "Being started or changed"
        case .stopping where recoverable: "Blocked by an unfinished stop"
        case .stopping: "Being stopped"
        case .corrupt where recordFiles.count > 1: "Blocked by several lease records"
        case .corrupt: "Blocked by a damaged lease record"
        }
    }

    /// The label, and which file is damaged if only a person can help.
    public func help(now: Date = Date()) -> String {
        guard state == .corrupt, !recoverable, !recordFiles.isEmpty else { return label(now: now) }
        return "\(label(now: now)):\n\(recordFiles.joined(separator: "\n"))"
    }
}

/// What stopped the emulator helper from creating an emulator or using a phone, in words for people. The
/// helper's own text and hints are written for commands.
public enum EmulatorLeaseMessage {
    public static func text(
        code: String?, message: String = "", details: EmulatorHelperErrorDetails
    ) -> String? {
        let name = details.avd ?? (details.phone == nil ? "This emulator" : "This phone")
        let holder = details.holder?.description() ?? "another task"
        switch code {
        case "LEASE_HELD":
            if details.holder?.isStale == true {
                return "\(name) was left leased by \(holder)."
            }
            return "\(name) is in use by \(holder). Wait for that task to finish, or stop it, then try again."
        case "LEASE_CORRUPT_RECORD":
            return "A lease record is damaged, so ADBuddy cannot tell whether \(details.avd ?? "this device") is in use.\(deletionAdvice(details))"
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
            return "ADBuddy could not confirm that \(details.avd ?? "the emulator") has stopped. Check its window, then try again."
        case "LEASE_ENDPOINT_MISMATCH":
            return "\(name) was started through another ADB server, so ADBuddy cannot check or change it."
        case "ADB_QUERY_FAILED":
            // Every emulator is identified before any is changed, so another one can be the cause.
            return details.serial.map { "\($0) did not answer, so ADBuddy cannot tell which emulators are in use.\n\n\(message)" }
        case "LEASE_HELPER_UNAVAILABLE":
            return "The emulator helper could not run, so ADBuddy cannot tell whether another task is using this device. Reinstall ADBuddy, or clear the helper override in Settings → Emulators."
        case "PHONE_ON_HOLD":
            return "This phone is on hold for its owner."
        default:
            return nil
        }
    }

    /// Names only the damaged file itself, never the folder that holds every task's lease.
    private static func deletionAdvice(_ details: EmulatorHelperErrorDetails) -> String {
        details.file.map { " If no task is using it, delete this file, then try again:\n\n\($0)" } ?? ""
    }
}
