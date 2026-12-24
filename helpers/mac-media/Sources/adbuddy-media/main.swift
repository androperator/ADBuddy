// Draws on images and videos for the `adbuddy` command, which is the only one to run this. It
// reads and writes only where it is told to, and answers with one line of JSON.

import Foundation
import MediaFraming

private struct Answer: Encodable {
    var version = Job.version
    var ok = true
    var frame: String?
    var step: String?
    var message: String?
}

private let arguments = CommandLine.arguments
private var answer = Answer()
do throws(Job.Failure) {
    let job = arguments.count == 3 ? arguments[1] : ""
    switch job {
    case "image":
        answer.frame = try await ImageJob(json: Data(arguments[2].utf8)).run()
    case "video":
        answer.frame = try await VideoJob(json: Data(arguments[2].utf8)).run()
    default:
        throw Job.Failure(step: "helper", message: "This program is a part of adbuddy.")
    }
} catch {
    answer.ok = false
    answer.step = error.step
    answer.message = error.message
}
FileHandle.standardOutput.write(try JSONEncoder().encode(answer) + Data("\n".utf8))
exit(answer.ok ? 0 : 1)
