import Foundation

/// How captures are made if nobody says otherwise. `adbuddy` keeps them in a file, so that agents
/// which use its MCP server get what was chosen in the app.
struct CaptureSettings: Decodable, Equatable, Sendable {
    struct Screenshot: Decodable, Equatable, Sendable {
        var frame = false
        var keepOriginal = false
        var halfSize = false
        /// Also for framed recordings.
        var label = false
    }

    struct Recording: Decodable, Equatable, Sendable {
        /// Megabits per second.
        var bitRate = 8
        /// Percent of the screen's own size.
        var scale = 100
        var showTaps = false
        var frame = false
    }

    /// The usual one if there is none.
    var folder: String?
    var screenshot = Screenshot()
    var recording = Recording()

    init() {}

    /// The options of `adbuddy settings set` that turn the other settings into these.
    func changes(from other: Self) -> [String] {
        func option<Value: Equatable>(_ name: String, _ value: KeyPath<Self, Value>, _ text: (Value) -> String) -> String? {
            self[keyPath: value] == other[keyPath: value] ? nil : "--\(name)=\(text(self[keyPath: value]))"
        }
        let onOff = { (isOn: Bool) in isOn ? "on" : "off" }
        return [
            option("folder", \.folder) { $0 ?? "default" },
            option("screenshot-frame", \.screenshot.frame, onOff),
            option("screenshot-keep-original", \.screenshot.keepOriginal, onOff),
            option("screenshot-half-size", \.screenshot.halfSize, onOff),
            option("screenshot-label", \.screenshot.label, onOff),
            option("recording-bit-rate", \.recording.bitRate, String.init),
            option("recording-scale", \.recording.scale, String.init),
            option("recording-show-taps", \.recording.showTaps, onOff),
            option("recording-frame", \.recording.frame, onOff),
        ].compactMap(\.self)
    }
}

typealias CaptureSettingsResult = Result<CaptureSettings, CommandLineToolError>

protocol CaptureSettingsKeeping: Sendable {
    func captureSettings() async -> CaptureSettingsResult
    /// Changes what the options name, and leaves alone what others changed meanwhile.
    func changeCaptureSettings(_ options: [String]) async -> CaptureSettingsResult
}
