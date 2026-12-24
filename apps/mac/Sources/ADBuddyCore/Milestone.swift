/// Something that happens once, or never. Only one task can wait for it.
public struct Milestone: Sendable {
    private let stream: AsyncStream<Void>
    private let continuation: AsyncStream<Void>.Continuation

    public init() {
        (stream, continuation) = AsyncStream.makeStream(of: Void.self)
    }

    public func reach() {
        continuation.yield()
        continuation.finish()
    }

    /// Does nothing if it was reached.
    public func giveUp() {
        continuation.finish()
    }

    /// Whether it was reached, as soon as that is known or the time is over.
    @discardableResult
    public func wait(atMost limit: Duration? = nil) async -> Bool {
        await withTaskGroup(of: Bool.self) { group in
            group.addTask { [stream] in
                for await _ in stream { return true }
                return false
            }
            if let limit {
                group.addTask {
                    try? await Task.sleep(for: limit)
                    return false
                }
            }
            let reached = await group.next() ?? false
            group.cancelAll()
            return reached
        }
    }
}
