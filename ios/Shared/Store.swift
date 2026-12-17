import Foundation
import UIKit

/// What the app and its two extensions share: which PC, and the key to it.
enum Store {
    struct Pairing: Codable, Equatable {
        var hosts: [String]
        var port: Int
        var fingerprint: String
        var token = ""
        var pc = ""
    }

    /// Signing tools may rename the group, so ask the profile what it became.
    static let group: String? = {
        let usual = "group.ca.orbit.link"
        guard let u = Bundle.main.url(forResource: "embedded", withExtension: "mobileprovision"),
              let d = try? Data(contentsOf: u),
              let a = d.range(of: Data("<plist".utf8)),
              let b = d.range(of: Data("</plist>".utf8)),
              let p = try? PropertyListSerialization.propertyList(from: d[a.lowerBound..<b.upperBound], format: nil) as? [String: Any],
              let e = p["Entitlements"] as? [String: Any],
              let g = e["com.apple.security.application-groups"] as? [String]
        else { return usual }
        return g.first { $0.contains("orbit") } ?? g.first ?? usual
    }()

    static let shared: UserDefaults = {
        // Without the group this would still work for the app alone.
        if let g = group, FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: g) != nil, let d = UserDefaults(suiteName: g) { return d }
        return .standard
    }()

    static var pairing: Pairing? {
        get { shared.data(forKey: "pairing").flatMap { try? JSONDecoder().decode(Pairing.self, from: $0) } }
        set { shared.set(newValue.flatMap { try? JSONEncoder().encode($0) }, forKey: "pairing") }
    }

    static var id: String {
        if let s = shared.string(forKey: "id") { return s }
        let s = "ios-" + UUID().uuidString.lowercased()
        shared.set(s, forKey: "id")
        return s
    }

    static var paired: Bool { !(pairing?.token ?? "").isEmpty }

    /// Where files land before they are put in their place.
    static let incoming = FileManager.default.temporaryDirectory.appendingPathComponent("in")

    static func connect(code: String = "", role: String = "", sink: orbit_sink) {
        guard let p = pairing else { return }
        let c: [String: Any] = [
            "hosts": p.hosts, "port": p.port, "fingerprint": p.fingerprint, "token": p.token, "pair": code, "role": role,
            "id": id, "name": UIDevice.current.name, "model": UIDevice.current.model, "dir": incoming.path,
        ]
        _ = orbit_start(json(c), sink)
    }

    /// Remembers the address that answered, so the next try starts there.
    static func connected(_ e: [String: Any]) {
        guard var p = pairing else { return }
        p.token = e["token"] as? String ?? p.token
        p.pc = e["pc"] as? String ?? p.pc
        p.hosts = e["hosts"] as? [String] ?? p.hosts
        if p != pairing { pairing = p }
    }

    static func json(_ v: Any) -> String {
        (try? JSONSerialization.data(withJSONObject: v)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    static func parse(_ s: UnsafePointer<CChar>?) -> [String: Any]? {
        guard let s else { return nil }
        return try? JSONSerialization.jsonObject(with: Data(bytes: s, count: strlen(s))) as? [String: Any]
    }

    @discardableResult
    static func send(_ type: String, _ fields: [String: Any] = [:]) -> Bool {
        var m = fields
        m["t"] = type
        let ok = orbit_send(json(m))
        #if targetEnvironment(simulator)
        NSLog("ORBIT send %@ %@", type, ok ? "ok" : "FAILED")
        #endif
        return ok
    }
}
