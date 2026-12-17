import Contacts
import UIKit

/// Answers the PC's requests with this phone's data.
@MainActor
final class Phone {
    static let shared = Phone()
    private let book = CNContactStore()
    private var watching = false
    private(set) var lastPcText = ""

    func hello() {
        battery()
        contacts()
        Photos.shared.sync()
        flush()
        guard !watching else { return }
        watching = true
        UIDevice.current.isBatteryMonitoringEnabled = true
        let n = NotificationCenter.default
        for name in [UIDevice.batteryLevelDidChangeNotification, UIDevice.batteryStateDidChangeNotification] {
            n.addObserver(forName: name, object: nil, queue: .main) { _ in MainActor.assumeIsolated { Phone.shared.battery() } }
        }
        n.addObserver(forName: .CNContactStoreDidChange, object: nil, queue: .main) { _ in MainActor.assumeIsolated { Phone.shared.contacts() } }
        battery()
    }

    private func battery() {
        let d = UIDevice.current
        guard d.batteryLevel >= 0 else { return }
        Store.send("Status", ["battery": Int((d.batteryLevel * 100).rounded()), "charging": d.batteryState != .unplugged])
    }

    func handle(_ m: [String: Any]) {
        let s = { (k: String) in m[k] as? String ?? "" }
        switch s("t") {
        case "GetContacts": contacts()
        case "SaveContact": save(m["contact"] as? [String: Any] ?? [:])
        case "GetPhotos": Photos.shared.page(m["offset"] as? Int ?? 0)
        case "GetThumb": Photos.shared.thumb(s("id"))
        case "GetPhoto": Photos.shared.send(s("id"))
        case "Clip":
            lastPcText = s("text")
            UIPasteboard.general.string = lastPcText
        case "Ring": Alive.shared.ring(m["on"] as? Bool ?? false); if m["on"] as? Bool != true { Alive.shared.resume() }
        case "Dial":
            let n = s("number").filter { $0.isNumber || "+*#,".contains($0) }
            ask("Call \(s("number"))?", "Tap to call from this iPhone", URL(string: "tel:" + (n.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(.init(charactersIn: "+"))) ?? "")))
        case "SendText":
            // iOS has no silent sending. Over Bluetooth the PC needs none of this.
            var u = URLComponents(string: "sms:")
            u?.path = s("address").filter { !$0.isWhitespace }
            let body = s("body").addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
            ask("Send your message?", s("body"), u?.string.flatMap { URL(string: $0 + "&body=" + body) })
        case "Camera":
            let front = m["front"] as? Bool ?? false
            if m["on"] as? Bool != true { Camera.shared.stop() } else if UIApplication.shared.applicationState == .active { Camera.shared.start(front: front) } else {
                ask("Use this iPhone as your webcam?", "Tap to start the camera", URL(string: "orbit://camera?front=\(front)"))
            }
        case "Dir":
            let items = (m["items"] as? [[String: Any]] ?? []).map { i in
                Core.Item(name: i["name"] as? String ?? "", path: i["path"] as? String ?? "", dir: i["dir"] as? Bool ?? false, size: (i["size"] as? NSNumber)?.int64Value ?? 0)
            }
            Core.shared.folder = (s("path"), items)
        case "Error": Core.shared.notice = s("text")
        default: break
        }
    }

    /// Opens it now if the app is in front, or asks with a notification.
    private func ask(_ title: String, _ body: String, _ link: URL?) {
        guard let link else { return }
        if UIApplication.shared.applicationState == .active { open(link) } else { Alerts.show(title, body, link: link) }
    }

    func open(_ u: URL) {
        if u.scheme == "orbit" {
            if u.host == "camera" { Camera.shared.start(front: u.query?.contains("front=true") ?? false) } else if u.host == "remote" { Core.shared.remote = Store.paired } else if u.host == "files" { Core.shared.browsing = Store.paired } else if !Core.shared.pair(u) { Core.shared.notice = "That isn't a current Orbit code" }
        } else {
            UIApplication.shared.open(u)
        }
    }

    // Messages the Shortcuts automation hands us

    func text(from: String, body: String) {
        var q = Store.shared.array(forKey: "texts") as? [[String: Any]] ?? []
        q.append(["from": from, "body": body, "time": Int(Date().timeIntervalSince1970 * 1000)])
        Store.shared.set(Array(q.suffix(500)), forKey: "texts")
        flush()
    }

    private func flush() {
        guard Core.shared.connected, let q = Store.shared.array(forKey: "texts") as? [[String: Any]], !q.isEmpty else { return }
        if q.allSatisfy({ Store.send("TextIn", $0) }) { Store.shared.removeObject(forKey: "texts") }
    }

    // Contacts

    private nonisolated static let keys = [CNContactFormatter.descriptorForRequiredKeys(for: .fullName), CNContactPhoneNumbersKey, CNContactEmailAddressesKey, CNContactOrganizationNameKey] as! [CNKeyDescriptor]

    private func allowed() async -> Bool {
        if CNContactStore.authorizationStatus(for: .contacts) == .notDetermined { return (try? await book.requestAccess(for: .contacts)) ?? false }
        return CNContactStore.authorizationStatus(for: .contacts) != .denied && CNContactStore.authorizationStatus(for: .contacts) != .restricted
    }

    func contacts() {
        Task {
            guard await allowed() else { return _ = Store.send("Error", ["text": "Allow contacts for Orbit in the iPhone's Settings"]) }
            let book = book
            let rows = await Task.detached { () -> [[String: Any]] in
                var out: [[String: Any]] = []
                let r = CNContactFetchRequest(keysToFetch: Phone.keys)
                r.sortOrder = .userDefault
                try? book.enumerateContacts(with: r) { c, _ in
                    let name = CNContactFormatter.string(from: c, style: .fullName) ?? c.organizationName
                    let mail = c.emailAddresses.first.map { $0.value as String } ?? ""
                    // One row for each number. The id says which, for edits.
                    for n in c.phoneNumbers { out.append(["name": name, "number": n.value.stringValue, "email": mail, "id": c.identifier + "|" + n.identifier]) }
                    if c.phoneNumbers.isEmpty { out.append(["name": name, "number": "", "email": mail, "id": c.identifier + "|"]) }
                }
                return out
            }.value
            Store.send("Contacts", ["items": rows])
        }
    }

    private func save(_ c: [String: Any]) {
        let s = { (k: String) in (c[k] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
        Task {
            guard await allowed() else { return _ = Store.send("Error", ["text": "Allow contacts for Orbit in the iPhone's Settings"]) }
            do {
                let id = s("id").components(separatedBy: "|")
                let new = s("id").isEmpty
                let p = new ? CNMutableContact() : try book.unifiedContact(withIdentifier: id[0], keysToFetch: Self.keys).mutableCopy() as! CNMutableContact
                if CNContactFormatter.string(from: p, style: .fullName) ?? p.organizationName != s("name"), let n = PersonNameComponentsFormatter().personNameComponents(from: s("name")) {
                    (p.givenName, p.middleName, p.familyName) = (n.givenName ?? "", n.middleName ?? "", n.familyName ?? "")
                }
                let phone = CNPhoneNumber(stringValue: s("number"))
                if let i = p.phoneNumbers.firstIndex(where: { id.count > 1 && $0.identifier == id[1] }) {
                    if s("number").isEmpty { p.phoneNumbers.remove(at: i) } else if p.phoneNumbers[i].value.stringValue != s("number") { p.phoneNumbers[i] = p.phoneNumbers[i].settingValue(phone) }
                } else if !s("number").isEmpty {
                    p.phoneNumbers.append(.init(label: CNLabelPhoneNumberMobile, value: phone))
                }
                let mail = s("email") as NSString
                if let e = p.emailAddresses.first {
                    if mail.length == 0 { p.emailAddresses.removeFirst() } else if e.value != mail { p.emailAddresses[0] = e.settingValue(mail) }
                } else if mail.length > 0 {
                    p.emailAddresses = [.init(label: CNLabelHome, value: mail)]
                }
                let r = CNSaveRequest()
                if new { r.add(p, toContainerWithIdentifier: nil) } else { r.update(p) }
                try book.execute(r)
                contacts()
            } catch {
                Store.send("Error", ["text": "The iPhone couldn't save that contact"])
            }
        }
    }
}
