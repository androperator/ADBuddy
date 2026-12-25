import Foundation

enum LogcatTableColumn: CaseIterable, Hashable {
    case time
    case processID
    case threadID
    case applicationID
    case level
    case tag
    case message

    var identifier: String {
        switch self {
        case .time:
            "time"
        case .processID:
            "processID"
        case .threadID:
            "threadID"
        case .applicationID:
            "applicationID"
        case .level:
            "level"
        case .tag:
            "tag"
        case .message:
            "message"
        }
    }

    var title: String {
        switch self {
        case .time:
            "Time"
        case .processID:
            "PID"
        case .threadID:
            "TID"
        case .applicationID:
            "Application ID"
        case .level:
            "Level"
        case .tag:
            "Tag"
        case .message:
            "Message"
        }
    }

    var width: CGFloat {
        switch self {
        case .time:
            88
        case .processID, .threadID:
            56
        case .applicationID:
            220
        case .level:
            42
        case .tag:
            160
        case .message:
            720
        }
    }

    var accessibilityLabel: String {
        switch self {
        case .time:
            "Time"
        case .processID:
            "Process ID"
        case .threadID:
            "Thread ID"
        case .applicationID:
            "Application ID"
        case .level:
            "Log level"
        case .tag:
            "Tag"
        case .message:
            "Message"
        }
    }

    static let configurableColumns: [LogcatTableColumn] = [
        .applicationID,
        .processID,
        .tag,
        .threadID,
    ]

    static func orderedColumns(from identifiers: [String]) -> [LogcatTableColumn] {
        var seenColumns = Set<LogcatTableColumn>()
        let storedColumns: [LogcatTableColumn] = identifiers.compactMap { identifier -> LogcatTableColumn? in
            let column = allCases.first { $0.identifier == identifier }
            guard let column, seenColumns.insert(column).inserted else {
                return nil
            }
            return column
        }
        return storedColumns + allCases.filter { !seenColumns.contains($0) }
    }

    static func visibleColumns(
        showsProcessID: Bool = false,
        showsThreadID: Bool = false,
        showsApplicationID: Bool = false,
        showsTag: Bool = true
    ) -> [LogcatTableColumn] {
        allCases.filter { column in
            switch column {
            case .processID:
                showsProcessID
            case .threadID:
                showsThreadID
            case .applicationID:
                showsApplicationID
            case .tag:
                showsTag
            case .time, .level, .message:
                true
            }
        }
    }
}
