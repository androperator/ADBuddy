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
