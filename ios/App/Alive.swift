import AVFoundation
import UserNotifications

/// Sounds: silence that keeps the link running while the app is in the
/// background, and the ring that helps find the phone.
@MainActor
final class Alive {
    static let shared = Alive()
    private var quiet: AVAudioPlayer?
    private var ring: AVAudioPlayer?
    private var on = false
    private var watching = false

    /// iOS suspends an app without something to do. It mixes with other
    /// sound, so music keeps playing.
    func set(_ on: Bool) {
        self.on = on
        if !watching {
            watching = true
            let n = NotificationCenter.default
            for name in [AVAudioSession.interruptionNotification, AVAudioSession.mediaServicesWereResetNotification] {
                n.addObserver(forName: name, object: nil, queue: .main) { m in
                    let began = (m.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt) == AVAudioSession.InterruptionType.began.rawValue
                    if !began { MainActor.assumeIsolated { Alive.shared.resume() } }
                }
            }
        }
        if on { resume() } else { quiet?.stop(); quiet = nil }
    }

    /// Also called whenever the app comes to the front.
    func resume() {
        guard on else { return }
        let s = AVAudioSession.sharedInstance()
        try? s.setCategory(.playback, options: .mixWithOthers)
        try? s.setActive(true)
        quiet = quiet ?? (try? AVAudioPlayer(data: Self.wave(seconds: 10) { _ in 0 }))
        quiet?.numberOfLoops = -1
        quiet?.play()
    }

    func ring(_ go: Bool) {
        ring?.stop()
        ring = nil
        guard go else { return }
        try? AVAudioSession.sharedInstance().setCategory(.playback, options: .duckOthers)
        try? AVAudioSession.sharedInstance().setActive(true)
        // Two notes, twice a second, loud even with the ringer off.
        ring = try? AVAudioPlayer(data: Self.wave(seconds: 1) { t in
            let part = t.truncatingRemainder(dividingBy: 0.5)
            return part < 0.36 ? 0.9 * sin(2 * .pi * (part < 0.18 ? 1046.5 : 1318.5) * t) : 0
        })
        ring?.numberOfLoops = 59
        ring?.play()
    }

    private static func wave(seconds: Int, _ f: (Double) -> Double) -> Data {
        let rate = 22_050
        let n = rate * seconds
        var d = Data()
        func put<T: FixedWidthInteger>(_ v: T) { withUnsafeBytes(of: v.littleEndian) { d.append(contentsOf: $0) } }
        d.append(contentsOf: "RIFF".utf8); put(UInt32(36 + n * 2)); d.append(contentsOf: "WAVEfmt ".utf8)
        put(UInt32(16)); put(UInt16(1)); put(UInt16(1)); put(UInt32(rate)); put(UInt32(rate * 2)); put(UInt16(2)); put(UInt16(16))
        d.append(contentsOf: "data".utf8); put(UInt32(n * 2))
        for i in 0..<n { put(Int16(max(-1, min(1, f(Double(i) / Double(rate)))) * 32_000)) }
        return d
    }
}

/// Notifications, for things iOS only lets the user do: start a call, send a
/// message, open the camera.
final class Alerts: NSObject, UNUserNotificationCenterDelegate {
    static let shared = Alerts()

    static func ask() {
        #if targetEnvironment(simulator)
        return
        #endif
        UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    static func show(_ title: String, _ body: String, link: URL?) {
        let c = UNMutableNotificationContent()
        (c.title, c.body) = (title, body)
        if let link { c.userInfo = ["link": link.absoluteString]; c.sound = .default }
        UNUserNotificationCenter.current().add(.init(identifier: UUID().uuidString, content: c, trigger: nil))
    }

    func userNotificationCenter(_: UNUserNotificationCenter, willPresent _: UNNotification) async -> UNNotificationPresentationOptions { [.banner, .list] }

    func userNotificationCenter(_: UNUserNotificationCenter, didReceive r: UNNotificationResponse) async {
        guard let s = r.notification.request.content.userInfo["link"] as? String, let u = URL(string: s) else { return }
        await MainActor.run { Phone.shared.open(u) }
    }
}
