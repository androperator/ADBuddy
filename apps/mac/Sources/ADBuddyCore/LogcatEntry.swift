import Foundation

public enum LogcatPriority: String, CaseIterable, Codable, Sendable {
    case verbose = "V"
    case debug = "D"
    case info = "I"
    case warn = "W"
    case error = "E"
    case assert = "A"

    public var severity: Int {
        switch self {
        case .verbose: 0
        case .debug: 1
        case .info: 2
        case .warn: 3
        case .error: 4
        case .assert: 5
        }
    }
}

/// One row of a log. A message with several lines has a row for each.
public struct LogcatEntry: Equatable, Identifiable, Sendable {
    /// Whoever keeps the entries numbers them.
    public var id: UInt64
    public let timestamp: Date
    public let priority: LogcatPriority
    public let processID: Int
    public let threadID: Int
    public let applicationID: String?
    public let tag: String
    public let message: String
    /// It stands for entries that are missing, and only its message means anything.
    public let isGap: Bool

    public init(
        id: UInt64 = 0,
        timestamp: Date,
        priority: LogcatPriority,
        processID: Int,
        threadID: Int,
        applicationID: String? = nil,
        tag: String,
        message: String
    ) {
        self.id = id
        self.timestamp = timestamp
        self.priority = priority
        self.processID = processID
        self.threadID = threadID
        self.applicationID = applicationID
        self.tag = tag
        self.message = message
        isGap = false
    }

    public init(gap message: String) {
        id = 0
        timestamp = .distantPast
        priority = .warn
        processID = 0
        threadID = 0
        applicationID = nil
        tag = ""
        self.message = message
        isGap = true
    }
}

public enum LogcatEvent: Equatable, Sendable {
    /// `isInstalled` is about the chosen app, and nil if there is none or the device does not say.
    case connected(isInstalled: Bool?)
    case entries([LogcatEntry])
    /// It goes on by itself once the device is back.
    case disconnected
}

public protocol LogcatFollowing: Sendable {
    /// Shows the newest entries and goes on with new ones, also after the device was away. Returns
    /// only if it cannot go on. Cancel the task to end it.
    ///
    /// Nothing more is read until `onEvent` has returned, so that nothing piles up in the app.
    func followLogcat(
        of device: AndroidDevice,
        sdk: AndroidSDK,
        package: String?,
        onEvent: @escaping @MainActor @Sendable (LogcatEvent) -> Void
    ) async -> CommandLineToolError
}

/// A line of `adbuddy logcat --follow` that has entries.
struct LogcatEntriesLine: Decodable {
    struct Content: Decodable { let entries: [Entry] }
    struct Entry: Decodable {
        let level: String
        let message: String
        let package: String?
        let pid: Int
        let tag: String
        let tid: Int
        let time: String
    }

    let protocolVersion: Int
    let data: Content

    var entries: [LogcatEntry] {
        data.entries.flatMap { entry in
            // Android calls it fatal, and Android Studio Assert.
            let priority = entry.level == "F" ? .assert : LogcatPriority(rawValue: entry.level) ?? .info
            let timestamp = Self.date(entry.time) ?? .distantPast
            let tag = Self.plain(entry.tag)
            return Self.lines(entry.message).map { line in
                LogcatEntry(
                    timestamp: timestamp, priority: priority, processID: entry.pid, threadID: entry.tid,
                    applicationID: entry.package, tag: tag, message: line
                )
            }
        }
    }

    /// At least one. Line breaks at the end make no lines.
    static func lines(_ message: String) -> [String] {
        var lines = message.split(omittingEmptySubsequences: false) { $0.isNewline }.map { plain(String($0)) }
        while lines.count > 1, lines.last?.isEmpty == true { lines.removeLast() }
        return lines
    }

    /// Without what could hide or reorder text, or do something where it is pasted.
    private static func plain(_ text: String) -> String {
        func isUnwanted(_ scalar: Unicode.Scalar) -> Bool {
            switch scalar.properties.generalCategory {
            case .control: scalar != "\t"
            // These reverse text. Others, such as joiners, belong to words and emoji.
            case .format: (0x202A...0x202E).contains(scalar.value) || (0x2066...0x2069).contains(scalar.value)
            default: false
            }
        }
        guard text.unicodeScalars.contains(where: isUnwanted) else { return text }
        return String(String.UnicodeScalarView(text.unicodeScalars.map { isUnwanted($0) ? " " : $0 }))
    }

    /// It is always like `2026-12-24T06:03:07.045123Z`. The formatters of Foundation take too long
    /// for thousands of these a second.
    static func date(_ text: String) -> Date? {
        let bytes = Array(text.utf8)
        guard bytes.count == 27, bytes[19] == UInt8(ascii: "."), bytes[26] == UInt8(ascii: "Z") else { return nil }
        func number(_ range: Range<Int>) -> Int? {
            var value = 0
            for byte in bytes[range] {
                guard (UInt8(ascii: "0")...UInt8(ascii: "9")).contains(byte) else { return nil }
                value = value * 10 + Int(byte - UInt8(ascii: "0"))
            }
            return value
        }
        guard let year = number(0..<4), let month = number(5..<7), let day = number(8..<10),
              let hour = number(11..<13), let minute = number(14..<16), let second = number(17..<19),
              let micros = number(20..<26) else { return nil }
        var parts = tm()
        parts.tm_year = Int32(year - 1900)
        parts.tm_mon = Int32(month - 1)
        parts.tm_mday = Int32(day)
        parts.tm_hour = Int32(hour)
        parts.tm_min = Int32(minute)
        parts.tm_sec = Int32(second)
        return Date(timeIntervalSince1970: Double(timegm(&parts)) + Double(micros) / 1_000_000)
    }
}
