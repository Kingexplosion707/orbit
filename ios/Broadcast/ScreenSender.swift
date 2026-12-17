import CoreImage
import ReplayKit

/// Sends this phone's screen to the PC. iOS runs it apart from the app and
/// stops it above 50 MB, so it holds one picture at a time.
final class ScreenSender: RPBroadcastSampleHandler {
    private let ci = CIContext(options: [.cacheIntermediates: false])
    private let space = CGColorSpace(name: CGColorSpace.sRGB)!
    private var last = CFAbsoluteTime(0)
    private static var current: ScreenSender?

    override func broadcastStarted(withSetupInfo setupInfo: [String: NSObject]?) {
        guard Store.paired else { return stop("Pair this iPhone with your PC in Orbit first.") }
        Self.current = self
        Store.connect(role: "screen") { s in
            guard let e = Store.parse(s) else { return }
            switch e["ev"] as? String {
            case "up": Store.connected(e)
            case "denied": ScreenSender.current?.stop("This iPhone is no longer paired with the PC.")
            default: break
            }
        }
    }

    override func broadcastFinished() {
        orbit_stop()
        Self.current = nil
    }

    private func stop(_ why: String) {
        finishBroadcastWithError(NSError(domain: "Orbit", code: 1, userInfo: [NSLocalizedDescriptionKey: why]))
    }

    override func processSampleBuffer(_ b: CMSampleBuffer, with type: RPSampleBufferType) {
        guard type == .video, let px = CMSampleBufferGetImageBuffer(b) else { return }
        let now = CFAbsoluteTimeGetCurrent()
        guard now - last > 0.03 else { return }
        last = now
        autoreleasepool {
            let way = (CMGetAttachment(b, key: RPVideoSampleOrientationKey as CFString, attachmentModeOut: nil) as? NSNumber)
                .flatMap { CGImagePropertyOrientation(rawValue: $0.uint32Value) } ?? .up
            var i = CIImage(cvPixelBuffer: px).oriented(way)
            let k = min(1, 1440 / max(i.extent.width, i.extent.height))
            i = i.transformed(by: .init(scaleX: k, y: k))
            let q = [CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String): 0.62]
            guard let j = ci.jpegRepresentation(of: i, colorSpace: space, options: q) else { return }
            _ = j.withUnsafeBytes { orbit_send_frame(1, 0, $0.bindMemory(to: UInt8.self).baseAddress, j.count) }
        }
    }
}
