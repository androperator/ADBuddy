import Darwin
import os

/// Picks ADB ports for units from the top of ADB's emulator range. Android
/// Emulators fill the same range from the bottom, and scripts expect them there.
public enum DroidSimPort {
    private static let lastPort = OSAllocatedUnfairLock<Int?>(initialState: nil)

    /// Avoids the previous port, whose endpoint may not be listening yet.
    public static func next() -> Int? {
        lastPort.withLock { last in
            last = firstAvailable(excluding: last, isFree: isFree)
            return last
        }
    }

    /// A unit's serial is `emulator-<port - 1>`, so both ports must be free.
    static func firstAvailable(excluding excluded: Int?, isFree: (Int) -> Bool) -> Int? {
        stride(from: 5585, through: 5555, by: -2).first {
            $0 != excluded && isFree($0) && isFree($0 - 1)
        }
    }

    private static func isFree(_ port: Int) -> Bool {
        let descriptor = socket(AF_INET, SOCK_STREAM, 0)
        guard descriptor >= 0 else {
            return false
        }
        defer { close(descriptor) }

        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_port = in_port_t(port).bigEndian
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        return withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(descriptor, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) == 0
            }
        }
    }
}
