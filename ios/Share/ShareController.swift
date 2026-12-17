import UIKit
import UniformTypeIdentifiers

/// Orbit in the share sheet: sends whatever was shared straight to the PC.
final class ShareController: UIViewController {
    private let label = UILabel()
    private let bar = UIProgressView(progressViewStyle: .default)
    private var left = 0
    private var failed = 0
    private static weak var current: ShareController?

    override func viewDidLoad() {
        super.viewDidLoad()
        Self.current = self
        let card = UIStackView()
        card.axis = .vertical
        card.spacing = 16
        card.isLayoutMarginsRelativeArrangement = true
        card.layoutMargins = .init(top: 24, left: 24, bottom: 24, right: 24)
        card.backgroundColor = .secondarySystemBackground
        card.layer.cornerRadius = 20
        label.font = .preferredFont(forTextStyle: .headline)
        label.adjustsFontForContentSizeCategory = true
        label.numberOfLines = 0
        label.textAlignment = .center
        bar.progressTintColor = UIColor(red: 1, green: 0.54, blue: 0.3, alpha: 1)
        let cancel = UIButton(configuration: .gray(), primaryAction: UIAction(title: "Cancel") { [weak self] _ in self?.close() })
        [label, bar, cancel].forEach(card.addArrangedSubview)
        card.translatesAutoresizingMaskIntoConstraints = false
        view.backgroundColor = .black.withAlphaComponent(0.35)
        view.addSubview(card)
        NSLayoutConstraint.activate([
            card.centerYAnchor.constraint(equalTo: view.centerYAnchor),
            card.centerXAnchor.constraint(equalTo: view.centerXAnchor),
            card.widthAnchor.constraint(equalToConstant: 300),
        ])
        guard Store.paired, let pc = Store.pairing?.pc else {
            label.text = "Open Orbit and pair it with your PC first."
            bar.isHidden = true
            return
        }
        label.text = "Looking for \(pc)"
        Store.connect(role: "share") { s in
            guard let e = Store.parse(s) else { return }
            DispatchQueue.main.async { ShareController.current?.event(e) }
        }
        collect()
    }

    private func event(_ e: [String: Any]) {
        switch e["ev"] as? String {
        case "up":
            Store.connected(e)
            label.text = "Sending to \(Store.pairing?.pc ?? "your PC")"
            texts.forEach { Store.send("Clip", ["text": $0]) }
            left -= texts.count
            texts = []
            ready = true
            done()
        case "down" where !ready:
            label.text = "Can't reach your PC. Is it on, and on the same Wi-Fi?"
        case "denied":
            label.text = e["reason"] as? String
        case "progress":
            bar.setProgress(Float((e["done"] as? Double ?? 0) / max(e["size"] as? Double ?? 1, 1)), animated: true)
        case "sent", "failed":
            failed += e["ev"] as? String == "failed" ? 1 : 0
            left -= 1
            done()
        default: break
        }
    }

    private var texts: [String] = []
    private var ready = false
    private var gathering = true

    private func done() {
        guard ready, !gathering, left <= 0 else { return }
        bar.setProgress(1, animated: true)
        label.text = failed == 0 ? "Sent" : "\(failed) could not be sent"
        // A moment for the last bytes to leave and the word to be read.
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.9) { self.close() }
    }

    private func close() {
        orbit_stop()
        extensionContext?.completeRequest(returningItems: nil)
    }

    private func collect() {
        let all = (extensionContext?.inputItems as? [NSExtensionItem] ?? []).flatMap { $0.attachments ?? [] }
        left = all.count
        Task { @MainActor in
            for p in all {
                let web = p.hasItemConformingToTypeIdentifier(UTType.url.identifier) && !p.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier)
                let plain = p.registeredTypeIdentifiers == [UTType.plainText.identifier]
                if web || plain {
                    let v = try? await p.loadItem(forTypeIdentifier: (web ? UTType.url : .plainText).identifier)
                    let t = (v as? URL)?.absoluteString ?? v as? String ?? ""
                    if ready { Store.send("Clip", ["text": t]); left -= 1 } else { texts.append(t) }
                } else if await !send(p) {
                    failed += 1
                    left -= 1
                }
            }
            gathering = false
            done()
        }
    }

    private func send(_ p: NSItemProvider) async -> Bool {
        guard let type = p.registeredTypeIdentifiers.first(where: { UTType($0)?.conforms(to: .data) == true }) ?? p.registeredTypeIdentifiers.first else { return false }
        return await withCheckedContinuation { c in
            p.loadFileRepresentation(forTypeIdentifier: type) { u, _ in
                // The core opens the file now, so it may vanish afterwards.
                guard let u else { return c.resume(returning: false) }
                c.resume(returning: orbit_send_file(u.path, u.lastPathComponent))
            }
        }
    }
}
