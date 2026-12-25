struct AndroidDisplaySize: Equatable, Sendable {
    let width: Int
    let height: Int

    init?(width: Int, height: Int) {
        guard width > 1, height > 1 else {
            return nil
        }
        self.width = width
        self.height = height
    }
}
