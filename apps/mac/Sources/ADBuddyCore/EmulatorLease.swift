import Foundation

/// Who holds an emulator, from its lease or a refusal's details.
///
/// Purposes and labels are written by other programs, so they are shortened to one line and shown as plain text.
public struct EmulatorLeaseHolder: Decodable, Equatable, Sendable {
    public let purpose: String?
    public let owner: String?
    public let expiresAt: Date?

    public init(purpose: String?, owner: String?, expiresAt: Date?) {
        self.purpose = purpose.flatMap(Self.singleLine)
        self.owner = owner.flatMap(Self.singleLine)
        self.expiresAt = expiresAt
    }

    private enum Key: String, CodingKey { case purpose, owner, expiresAt }
    private struct Owner: Decodable { let label: String? }

    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Key.self)
        let expiry = try? values.decode(String.self, forKey: .expiresAt)
        self.init(
            purpose: try? values.decode(String.self, forKey: .purpose),
            owner: (try? values.decode(Owner.self, forKey: .owner))?.label,
            expiresAt: expiry.flatMap(Self.date)
        )
    }

    static func singleLine(_ text: String) -> String? {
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
