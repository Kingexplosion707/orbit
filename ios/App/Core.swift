import Combine
import SwiftUI
import UIKit

/// The app's side of the link, and everything the screens show.
@MainActor
final class Core: ObservableObject {
    static let shared = Core()

    struct Item: Identifiable, Equatable {
        let name, path: String
        let dir: Bool
        let size: Int64
        var id: String { path }
    }

    @Published private(set) var connected = false
    @Published private(set) var status = ""
    @Published private(set) var pc = Store.pairing?.pc ?? ""
    @Published private(set) var paired = Store.paired
    /// What is crossing now, and how far along it is.
    @Published private(set) var transfer: (name: String, incoming: Bool, part: Double)?
    @Published private(set) var received: [URL] = []
    @Published var folder: (path: String, items: [Item])?
    @Published var notice: String?
    /// Screens other parts of iOS can open, with orbit://remote and orbit://files.
    @Published var remote = false
    @Published var browsing = false

    @AppStorage("stay") var stay = true
    @AppStorage("savePhotos") var savePhotos = true

    private var started = false

    private init() {
        loadReceived()
    }

    // Pairing

    /// Reads an orbit://pair link, from the QR code in Orbit on the PC.
    func pair(_ u: URL) -> Bool {
        guard u.scheme == "orbit", u.host == "pair", let q = URLComponents(url: u, resolvingAgainstBaseURL: false)?.queryItems else { return false }
        let v = Dictionary(q.compactMap { i in i.value.map { (i.name, $0) } }, uniquingKeysWith: { a, _ in a })
        let hosts = (v["h"] ?? "").split(separator: ",").map(String.init)
        guard !hosts.isEmpty, let port = Int(v["p"] ?? ""), (1...65535).contains(port), let code = v["c"], let f = v["f"],
              f.wholeMatch(of: /[0-9a-f]{64}/) != nil else { return false }
        Store.pairing = .init(hosts: hosts, port: port, fingerprint: f)
        paired = false
        connected = false
        status = "Connecting"
        start(code: code)
        return true
    }

    func forget() {
        orbit_stop()
        Store.pairing = nil
        (paired, connected, pc, status, started) = (false, false, "", "", false)
        Alive.shared.set(false)
    }

    func start(code: String = "") {
        guard Store.pairing != nil, !started || !code.isEmpty else { return orbit_wake() }
        started = true
        Store.connect(code: code) { s in
            guard let e = Store.parse(s) else { return }
            DispatchQueue.main.async { MainActor.assumeIsolated { Core.shared.event(e) } }
        }
        Alive.shared.set(stay)
    }

    /// For shortcuts, which may start the app just to send one thing.
    func reach(seconds: Double = 8) async -> Bool {
        start()
        for _ in 0..<Int(seconds * 10) where !connected { try? await Task.sleep(for: .milliseconds(100)) }
        return connected
    }

    private func event(_ e: [String: Any]) {
        switch e["ev"] as? String {
        case "up":
            Store.connected(e)
            (connected, paired, status, pc) = (true, true, "Connected", Store.pairing?.pc ?? "")
            Phone.shared.hello()
            Alerts.ask()
        case "down":
            connected = false
            transfer = nil
            Camera.shared.stop()
            status = paired ? "Looking for \(pc.isEmpty ? "your PC" : pc)" : "Can't reach the PC. Check that both are on the same Wi-Fi, that Windows Firewall allows Orbit, and that this app may use the local network."
        case "denied":
            (connected, paired, started) = (false, false, false)
            Store.pairing = nil
            status = e["reason"] as? String ?? "The PC said no"
        case "msg":
            if let m = e["msg"] as? [String: Any] { Phone.shared.handle(m) }
        case "progress":
            let part = (e["done"] as? Double ?? 0) / max(e["size"] as? Double ?? 1, 1)
            transfer = (e["name"] as? String ?? "", e["in"] as? Bool ?? false, part)
        case "file":
            transfer = nil
            if let p = e["path"] as? String { keep(URL(fileURLWithPath: p), name: e["name"] as? String ?? "file") }
        case "sent":
            transfer = nil
        case "failed":
            transfer = nil
            notice = "\(e["name"] as? String ?? "A file") didn't finish"
        default: break
        }
    }

    // Files

    private static let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]

    private func loadReceived() {
        let keys: [URLResourceKey] = [.contentModificationDateKey, .isRegularFileKey]
        let all = (try? FileManager.default.contentsOfDirectory(at: Self.documents, includingPropertiesForKeys: keys, options: .skipsHiddenFiles)) ?? []
        let when = { (u: URL) in (try? u.resourceValues(forKeys: Set(keys)))?.contentModificationDate ?? .distantPast }
        received = all.filter { (try? $0.resourceValues(forKeys: Set(keys)))?.isRegularFile == true }.sorted { when($0) > when($1) }
    }

    private func keep(_ from: URL, name: String) {
        var to = Self.documents.appendingPathComponent(name)
        let (stem, ext) = (to.deletingPathExtension().lastPathComponent, to.pathExtension)
        var n = 2
        while FileManager.default.fileExists(atPath: to.path) {
            to = Self.documents.appendingPathComponent(ext.isEmpty ? "\(stem) \(n)" : "\(stem) \(n).\(ext)")
            n += 1
        }
        do {
            try FileManager.default.moveItem(at: from, to: to)
            try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: to.path)
            loadReceived()
            Photos.shared.add(to, if: savePhotos)
            Alerts.show("\(name) arrived", "From \(pc)", link: nil)
        } catch { notice = "Couldn't save \(name)" }
    }

    func remove(_ u: URL) {
        try? FileManager.default.removeItem(at: u)
        loadReceived()
    }

    func send(files: [URL]) {
        for u in files {
            let open = u.startAccessingSecurityScopedResource()
            if !orbit_send_file(u.path, u.lastPathComponent) { notice = "Couldn't read \(u.lastPathComponent)" }
            if open { u.stopAccessingSecurityScopedResource() }
        }
    }

    func browse(_ path: String) {
        if !Store.send("Ls", ["path": path]) { notice = "Your PC isn't connected" }
    }
}
