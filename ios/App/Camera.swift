import AVFoundation
import CoreImage
import SwiftUI

/// Streams the camera to the PC, where it becomes a webcam.
final class Camera: NSObject, ObservableObject, AVCaptureVideoDataOutputSampleBufferDelegate {
    static let shared = Camera()
    @MainActor @Published private(set) var on = false
    @MainActor @Published private(set) var front = false

    let session = AVCaptureSession()
    private let work = DispatchQueue(label: "orbit.camera")
    private let output = AVCaptureVideoDataOutput()
    private let ci = CIContext(options: [.cacheIntermediates: false])
    private let space = CGColorSpace(name: CGColorSpace.sRGB)!
    private var level: AVCaptureDevice.RotationCoordinator?
    private var turning: NSKeyValueObservation?

    @MainActor func start(front: Bool) {
        Task {
            guard await AVCaptureDevice.requestAccess(for: .video) else { return _ = Store.send("Error", ["text": "Allow the camera for Orbit in the iPhone's Settings"]) }
            self.front = front
            on = true
            UIApplication.shared.isIdleTimerDisabled = true
            Store.send("Video", ["stream": 0, "on": true])
            work.async { self.run(front) }
        }
    }

    @MainActor func stop() {
        guard on else { return }
        on = false
        UIApplication.shared.isIdleTimerDisabled = false
        Store.send("Video", ["stream": 0, "on": false])
        work.async { self.session.stopRunning() }
    }

    private func run(_ front: Bool) {
        guard let d = AVCaptureDevice.default(.builtInWideAngleCamera, for: .video, position: front ? .front : .back), let i = try? AVCaptureDeviceInput(device: d) else { return }
        session.beginConfiguration()
        session.sessionPreset = .hd1280x720
        session.inputs.forEach(session.removeInput)
        if session.canAddInput(i) { session.addInput(i) }
        if session.outputs.isEmpty, session.canAddOutput(output) {
            output.alwaysDiscardsLateVideoFrames = true
            output.setSampleBufferDelegate(self, queue: work)
            session.addOutput(output)
        }
        session.commitConfiguration()
        // Keeps the picture upright however the phone is held.
        let l = AVCaptureDevice.RotationCoordinator(device: d, previewLayer: nil)
        level = l
        turning = l.observe(\.videoRotationAngleForHorizonLevelCapture, options: [.initial, .new]) { [weak self] l, _ in
            let a = l.videoRotationAngleForHorizonLevelCapture
            self?.work.async {
                guard let c = self?.output.connection(with: .video), c.isVideoRotationAngleSupported(a) else { return }
                c.videoRotationAngle = a
            }
        }
        session.startRunning()
    }

    func captureOutput(_: AVCaptureOutput, didOutput b: CMSampleBuffer, from _: AVCaptureConnection) {
        guard let px = CMSampleBufferGetImageBuffer(b) else { return }
        autoreleasepool {
            let q = [CIImageRepresentationOption(rawValue: kCGImageDestinationLossyCompressionQuality as String): 0.7]
            guard let j = ci.jpegRepresentation(of: CIImage(cvPixelBuffer: px), colorSpace: space, options: q) else { return }
            _ = j.withUnsafeBytes { orbit_send_frame(0, 0, $0.bindMemory(to: UInt8.self).baseAddress, j.count) }
        }
    }
}

struct CameraPreview: UIViewRepresentable {
    final class Layer: UIView {
        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }
    }
    func makeUIView(context: Context) -> Layer {
        let v = Layer()
        let l = v.layer as! AVCaptureVideoPreviewLayer
        l.session = Camera.shared.session
        l.videoGravity = .resizeAspect
        return v
    }
    func updateUIView(_: Layer, context: Context) {}
}

struct CameraScreen: View {
    @ObservedObject var camera = Camera.shared
    var body: some View {
        ZStack(alignment: .bottom) {
            Color.black.ignoresSafeArea()
            CameraPreview().ignoresSafeArea()
            HStack(spacing: 14) {
                Button("Flip", systemImage: "arrow.triangle.2.circlepath.camera") { camera.start(front: !camera.front) }
                Button("Stop", systemImage: "stop.fill") { camera.stop() }.tint(.red)
            }
            .buttonStyle(.borderedProminent).controlSize(.large).padding(.bottom, 28)
        }
        .overlay(alignment: .top) {
            Text("Your PC sees this as OBS Virtual Camera").font(.footnote).padding(10).background(.thinMaterial, in: Capsule()).padding(.top, 8)
        }
    }
}
