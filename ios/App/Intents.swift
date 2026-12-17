import AppIntents
import UniformTypeIdentifiers

/// For a Shortcuts automation: when I get a message, pass it to the PC.
struct TextToPC: AppIntent {
    static let title: LocalizedStringResource = "Send Message to PC"
    static let description = IntentDescription("Copies a text you received into Orbit on your PC. Use it in an automation that runs when you get a message.")
    @Parameter(title: "Sender") var sender: String
    @Parameter(title: "Message") var message: String
    static var parameterSummary: some ParameterSummary { Summary("Send \(\.$message) from \(\.$sender) to the PC") }

    @MainActor func perform() async throws -> some IntentResult {
        // Kept until the PC is reachable, so nothing is lost while you're out.
        Phone.shared.text(from: sender, body: message)
        _ = await Core.shared.reach()
        return .result()
    }
}

struct ClipToPC: AppIntent {
    static let title: LocalizedStringResource = "Copy to PC"
    static let description = IntentDescription("Puts text on your PC's clipboard.")
    @Parameter(title: "Text") var text: String
    static var parameterSummary: some ParameterSummary { Summary("Copy \(\.$text) to the PC") }

    @MainActor func perform() async throws -> some IntentResult {
        guard await Core.shared.reach() else { throw Away.away }
        Store.send("Clip", ["text": text])
        return .result()
    }
}

struct FilesToPC: AppIntent {
    static let title: LocalizedStringResource = "Send Files to PC"
    static let description = IntentDescription("Sends files to your PC.")
    @Parameter(title: "Files", supportedTypeIdentifiers: ["public.data"]) var files: [IntentFile]
    static var parameterSummary: some ParameterSummary { Summary("Send \(\.$files) to the PC") }

    @MainActor func perform() async throws -> some IntentResult {
        guard await Core.shared.reach() else { throw Away.away }
        for f in files {
            let u = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            try f.data.write(to: u)
            _ = orbit_send_file(u.path, f.filename)
            try? FileManager.default.removeItem(at: u)
        }
        return .result()
    }
}

enum Away: Error, CustomLocalizedStringResourceConvertible {
    case away
    var localizedStringResource: LocalizedStringResource { "Your PC isn't reachable. Is it on, and on the same Wi-Fi?" }
}
