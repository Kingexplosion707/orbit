import CryptoKit
import SwiftUI

/// The PC's screen and its mouse and keyboard, over the same certificate.
@MainActor
final class Remote: NSObject, ObservableObject {
    @Published var picture: UIImage?
    @Published var monitors = 1
    @Published var monitor = 0 { didSet { view(on: watching) } }
    @Published var problem = ""
    private var socket: URLSessionWebSocketTask?
    private var session: URLSession?
    private var watching = false
    private var open = false

    func start() {
        guard let p = Store.pairing, let host = p.hosts.first, let u = URL(string: "wss://\(host):\(p.port)/api/ws") else { return }
        open = true
        var r = URLRequest(url: u)
        r.setValue("orbit=\(Store.id).\(p.token)", forHTTPHeaderField: "Cookie")
        let c = URLSessionConfiguration.ephemeral
        c.httpShouldSetCookies = false
        let s = URLSession(configuration: c, delegate: Pin(p.fingerprint), delegateQueue: nil)
        let t = s.webSocketTask(with: r)
        t.maximumMessageSize = 16 << 20
        (session, socket) = (s, t)
        t.resume()
        view(on: true)
        Task { await listen(t) }
    }

    func stop() {
        open = false
        socket?.cancel(with: .goingAway, reason: nil)
        session?.invalidateAndCancel()
        (socket, session, picture) = (nil, nil, nil)
    }

    private func listen(_ t: URLSessionWebSocketTask) async {
        do {
            while true {
                switch try await t.receive() {
                case .data(let d):
                    let i = await Task.detached { UIImage(data: d)?.preparingForDisplay() }.value
                    if let i { picture = i; problem = "" }
                    say(["m": "ack"])
                case .string(let s):
                    let m = (try? JSONSerialization.jsonObject(with: Data(s.utf8))) as? [String: Any] ?? [:]
                    if let n = m["monitors"] as? Int { monitors = max(n, 1) }
                    if m["denied"] != nil { problem = "Remote control is off for this phone. Turn it on in Orbit on the PC." }
                @unknown default: break
                }
            }
        } catch {
            guard open, socket === t else { return }
            problem = "Reconnecting"
            session?.invalidateAndCancel()
            try? await Task.sleep(for: .seconds(2))
            if open { start() }
        }
    }

    private func view(on: Bool) {
        watching = on
        let w = Int(max(UIScreen.main.nativeBounds.width, UIScreen.main.nativeBounds.height))
        say(["m": "view", "on": on, "mon": monitor, "w": min(w, 1920)])
    }

    func say(_ m: [String: Any]) { socket?.send(.string(Store.json(m))) { _ in } }
    func key(_ k: String) { say(["m": "key", "k": k]) }
    func click(right: Bool = false) {
        say(["m": "btn", "r": right, "d": true])
        say(["m": "btn", "r": right, "d": false])
    }
}

/// Accepts the paired PC's certificate and no other.
final class Pin: NSObject, URLSessionDelegate {
    private let fingerprint: String
    init(_ f: String) { fingerprint = f }
    func urlSession(_: URLSession, didReceive c: URLAuthenticationChallenge) async -> (URLSession.AuthChallengeDisposition, URLCredential?) {
        guard let t = c.protectionSpace.serverTrust, let leaf = (SecTrustCopyCertificateChain(t) as? [SecCertificate])?.first else { return (.cancelAuthenticationChallenge, nil) }
        let f = SHA256.hash(data: SecCertificateCopyData(leaf) as Data).map { String(format: "%02x", $0) }.joined()
        return f == fingerprint ? (.useCredential, URLCredential(trust: t)) : (.cancelAuthenticationChallenge, nil)
    }
}

struct RemoteScreen: View {
    @StateObject private var pc = Remote()
    @Environment(\.dismiss) private var dismiss
    /// Touch points at the picture. The trackpad moves the pointer from where it is.
    @AppStorage("trackpad") private var trackpad = false
    @State private var typing = false
    @State private var last = CGSize.zero
    @State private var dragging = false

    var body: some View {
        VStack(spacing: 0) {
            GeometryReader { g in
                let size = fit(pc.picture?.size ?? .init(width: 16, height: 9), g.size)
                ZStack {
                    Color.black
                    if let i = pc.picture { Image(uiImage: i).resizable().frame(width: size.width, height: size.height) } else { ProgressView() }
                    if !pc.problem.isEmpty { Text(pc.problem).multilineTextAlignment(.center).padding().background(.thinMaterial, in: RoundedRectangle(cornerRadius: 12)).padding() }
                    Touches(trackpad: trackpad, area: size) { pc.say($0) } click: { pc.click(right: $0) }
                }
            }
            HStack(spacing: 0) {
                tool("Close", "xmark") { dismiss() }
                tool(trackpad ? "Touch" : "Trackpad", trackpad ? "hand.point.up.left" : "rectangle.and.hand.point.up.left") { trackpad.toggle() }
                tool("Keyboard", "keyboard") { typing.toggle() }
                Menu {
                    ForEach([("Escape", "esc"), ("Tab", "tab"), ("Windows key", "win"), ("Up", "up"), ("Down", "down"), ("Left", "left"), ("Right", "right")], id: \.1) { n, k in Button(n) { pc.key(k) } }
                    Divider()
                    ForEach([("Play or pause", "play"), ("Next song", "next"), ("Previous song", "prev"), ("Louder", "volup"), ("Quieter", "voldown"), ("Mute", "mute")], id: \.1) { n, k in Button(n) { pc.key(k) } }
                    Divider()
                    Button("Lock the PC", role: .destructive) { pc.key("lock") }
                } label: { Label("Keys", systemImage: "command").labelStyle(.iconOnly).frame(maxWidth: .infinity, minHeight: 48) }
                if pc.monitors > 1 { tool("Screen \(pc.monitor + 1)", "display.2") { pc.monitor = (pc.monitor + 1) % pc.monitors } }
            }
            .background(Look.side)
            Keys(active: $typing) { pc.say(["m": "text", "s": $0]) } key: { pc.key($0) }.frame(width: 0, height: 0)
        }
        .background(.black)
        .statusBarHidden()
        .persistentSystemOverlays(.hidden)
        .onAppear { pc.start(); UIApplication.shared.isIdleTimerDisabled = true }
        .onDisappear { pc.stop(); UIApplication.shared.isIdleTimerDisabled = false }
    }

    private func tool(_ name: String, _ icon: String, _ go: @escaping () -> Void) -> some View {
        Button(action: go) { Label(name, systemImage: icon).labelStyle(.iconOnly).frame(maxWidth: .infinity, minHeight: 48) }
    }

    private func fit(_ p: CGSize, _ v: CGSize) -> CGSize {
        let k = min(v.width / max(p.width, 1), v.height / max(p.height, 1))
        return .init(width: p.width * k, height: p.height * k)
    }
}

/// One finger points, a tap clicks, a long press drags, two fingers scroll
/// or right-click.
private struct Touches: UIViewRepresentable {
    let trackpad: Bool
    let area: CGSize
    let say: ([String: Any]) -> Void
    let click: (Bool) -> Void

    func makeCoordinator() -> Hand { Hand(self) }
    func updateUIView(_: UIView, context: Context) { context.coordinator.of = self }
    func makeUIView(context: Context) -> UIView {
        let v = UIView(), h = context.coordinator
        let move = UIPanGestureRecognizer(target: h, action: #selector(Hand.move)); move.maximumNumberOfTouches = 1
        let scroll = UIPanGestureRecognizer(target: h, action: #selector(Hand.scroll)); (scroll.minimumNumberOfTouches, scroll.maximumNumberOfTouches) = (2, 2)
        let tap = UITapGestureRecognizer(target: h, action: #selector(Hand.tap))
        let two = UITapGestureRecognizer(target: h, action: #selector(Hand.two)); two.numberOfTouchesRequired = 2
        let hold = UILongPressGestureRecognizer(target: h, action: #selector(Hand.hold)); hold.minimumPressDuration = 0.35
        [move, scroll, tap, two, hold].forEach(v.addGestureRecognizer)
        return v
    }

    final class Hand: NSObject {
        var of: Touches
        private var held = CGPoint.zero
        init(_ o: Touches) { of = o }

        private func point(_ g: UIGestureRecognizer) {
            guard !of.trackpad, let v = g.view, of.area.width > 0 else { return }
            let p = g.location(in: v)
            of.say(["m": "to", "x": (p.x - (v.bounds.width - of.area.width) / 2) / of.area.width, "y": (p.y - (v.bounds.height - of.area.height) / 2) / of.area.height])
        }
        private func shift(_ d: CGPoint) { of.say(["m": "move", "x": (d.x * 2.2).rounded(), "y": (d.y * 2.2).rounded()]) }

        @objc func move(_ g: UIPanGestureRecognizer) {
            if of.trackpad { shift(g.translation(in: g.view)); g.setTranslation(.zero, in: g.view) } else { point(g) }
        }
        @objc func scroll(_ g: UIPanGestureRecognizer) {
            let y = g.translation(in: g.view).y
            guard abs(y) > 2 else { return }
            of.say(["m": "wheel", "y": (y * 4).rounded()])
            g.setTranslation(.zero, in: g.view)
        }
        @objc func tap(_ g: UITapGestureRecognizer) { point(g); of.click(false) }
        @objc func two(_ g: UITapGestureRecognizer) { point(g); of.click(true) }
        @objc func hold(_ g: UILongPressGestureRecognizer) {
            let p = g.location(in: g.view)
            switch g.state {
            case .began:
                point(g); held = p
                of.say(["m": "btn", "r": false, "d": true])
                UIImpactFeedbackGenerator(style: .medium).impactOccurred()
            case .changed:
                if of.trackpad { shift(.init(x: p.x - held.x, y: p.y - held.y)); held = p } else { point(g) }
            case .ended, .cancelled, .failed:
                of.say(["m": "btn", "r": false, "d": false])
            default: break
            }
        }
    }
}

/// Brings up the keyboard and passes each letter on.
private struct Keys: UIViewRepresentable {
    @Binding var active: Bool
    let text: (String) -> Void
    let key: (String) -> Void

    final class Field: UIView, UIKeyInput {
        var text: (String) -> Void = { _ in }
        var key: (String) -> Void = { _ in }
        var gone: () -> Void = {}
        var autocorrectionType = UITextAutocorrectionType.no
        var autocapitalizationType = UITextAutocapitalizationType.none
        var hasText: Bool { true }
        override var canBecomeFirstResponder: Bool { true }
        func insertText(_ t: String) { if t == "\n" { key("enter") } else { text(t) } }
        func deleteBackward() { key("back") }
        override func resignFirstResponder() -> Bool { gone(); return super.resignFirstResponder() }
    }
    func makeUIView(context: Context) -> Field { Field() }
    func updateUIView(_ f: Field, context: Context) {
        (f.text, f.key) = (text, key)
        f.gone = { DispatchQueue.main.async { active = false } }
        DispatchQueue.main.async {
            if active, !f.isFirstResponder { _ = f.becomeFirstResponder() }
            if !active, f.isFirstResponder { _ = f.resignFirstResponder() }
        }
    }
}
