public struct AndroidDisplaySize: Equatable, Sendable {
    public let width: Int
    public let height: Int

    public init?(width: Int, height: Int) {
        guard width > 1, height > 1 else {
            return nil
        }
        self.width = width
        self.height = height
    }
}

public enum AndroidDisplaySizeParser {
    public static func parse(_ output: String) -> AndroidDisplaySize? {
        parse(output, prefix: "Physical size:")
    }

    public static func parseOverride(_ output: String) -> AndroidDisplaySize? {
        parse(output, prefix: "Override size:")
    }

    private static func parse(_ output: String, prefix: String) -> AndroidDisplaySize? {
        for line in output.split(whereSeparator: \.isNewline) {
            let trimmedLine = line.trimmingCharacters(in: .whitespacesAndNewlines)
            guard trimmedLine.hasPrefix(prefix) else {
                continue
            }

            let dimensions = trimmedLine.dropFirst(prefix.count)
                .trimmingCharacters(in: .whitespaces)
                .split(separator: "x", maxSplits: 1)
            guard dimensions.count == 2,
                  let width = Int(dimensions[0]),
                  let height = Int(dimensions[1]) else {
                return nil
            }
            return AndroidDisplaySize(width: width, height: height)
        }

        return nil
    }
}
