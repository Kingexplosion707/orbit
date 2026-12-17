import AVFoundation
import PhotosUI
import QuickLook
import ReplayKit
import SwiftUI
import UniformTypeIdentifiers
import UserNotifications
import VisionKit

enum Look {
    static func c(_ r: Double, _ g: Double, _ b: Double) -> Color { Color(red: r / 255, green: g / 255, blue: b / 255) }
    static let back = c(22, 27, 38), side = c(17, 21, 30), card = c(32, 39, 54), ink = c(244, 239, 230), dim = c(163, 173, 192), hot = c(255, 138, 76), onHot = c(34, 19, 10), good = c(111, 207, 151)
}

@main
struct OrbitApp: App {
    @Environment(\.scenePhase) private var phase
    @ObservedObject private var core = Core.shared
    @ObservedObject private var camera = Camera.shared

    init() {
        UNUserNotificationCenter.current().delegate = Alerts.shared
        // Not only once in front: a permission question can hold that up.
        Task { @MainActor in Core.shared.start() }
        #if targetEnvironment(simulator)
        // The test has nobody to tap "Open in Orbit" for it.
        Task { @MainActor in
            for s in (ProcessInfo.processInfo.environment["ORBIT_OPEN"] ?? "").split(separator: " ") {
                if let u = URL(string: String(s)) { Phone.shared.open(u) }
                try? await Task.sleep(for: .seconds(12))
            }
        }
        #endif
    }

    var body: some Scene {
        WindowGroup {
            Group { if core.paired { Home() } else { Pair() } }
                .tint(Look.hot)
                .foregroundStyle(Look.ink)
                .preferredColorScheme(.dark)
                .onOpenURL { Phone.shared.open($0) }
                .fullScreenCover(isPresented: .init(get: { camera.on }, set: { if !$0 { camera.stop() } })) { CameraScreen().tint(Look.hot) }
                .alert(core.notice ?? "", isPresented: .init(get: { core.notice != nil }, set: { if !$0 { core.notice = nil } })) { Button("OK") {} }
        }
        .onChange(of: phase, initial: true) { _, p in
            if p == .active { core.start(); Alive.shared.resume(); orbit_wake() }
            // iOS cuts the camera off in the background, so say so to the PC.
            if p == .background { camera.stop() }
        }
    }
}

struct Pair: View {
    @ObservedObject private var core = Core.shared
    @State private var scanning = false

    var body: some View {
        VStack(spacing: 18) {
            Spacer()
            Image("Orb").resizable().frame(width: 120, height: 120).accessibilityHidden(true)
            Text("Orbit").font(.largeTitle.bold())
            Text("On your PC, open Orbit, choose Add a phone, then Show pairing codes. Scan the code called Orbit app.")
                .multilineTextAlignment(.center).foregroundStyle(Look.dim)
            if !core.status.isEmpty { Text(core.status).multilineTextAlignment(.center) }
            Spacer()
            Button { scan() } label: { Text("Scan the code").frame(maxWidth: .infinity) }
                .buttonStyle(.borderedProminent).controlSize(.large).foregroundStyle(Look.onHot)
            PasteButton(payloadType: String.self) { s in
                DispatchQueue.main.async { if let u = s.first.flatMap({ URL(string: $0.trimmingCharacters(in: .whitespacesAndNewlines)) }) { Phone.shared.open(u) } }
            }
            .tint(Look.card)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Look.back)
        .sheet(isPresented: $scanning) { Scanner { s in scanning = false; if let u = URL(string: s) { Phone.shared.open(u) } }.ignoresSafeArea() }
    }

    private func scan() {
        Task {
            if await AVCaptureDevice.requestAccess(for: .video), DataScannerViewController.isSupported { scanning = true } else { core.notice = "Allow the camera for Orbit in Settings, or scan the code with the Camera app." }
        }
    }
}

private struct Scanner: UIViewControllerRepresentable {
    let found: (String) -> Void
    func makeCoordinator() -> Eye { Eye(found) }
    func makeUIViewController(context: Context) -> DataScannerViewController {
        let v = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])], isHighlightingEnabled: true)
        v.delegate = context.coordinator
        DispatchQueue.main.async { try? v.startScanning() }
        return v
    }
    func updateUIViewController(_: DataScannerViewController, context: Context) {}
    final class Eye: NSObject, DataScannerViewControllerDelegate {
        private var found: ((String) -> Void)?
        init(_ f: @escaping (String) -> Void) { found = f }
        func dataScanner(_ v: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            for case .barcode(let b) in items {
                guard let s = b.payloadStringValue, s.hasPrefix("orbit://pair") else { continue }
                v.stopScanning()
                found?(s)
                found = nil
                return
            }
        }
    }
}

struct Home: View {
    @ObservedObject private var core = Core.shared
    @State private var picking = false
    @State private var photos: [PhotosPickerItem] = []
    @State private var look: URL?

    var body: some View {
        NavigationStack {
            List {
                Section {
                    HStack(spacing: 14) {
                        Image("Orb").resizable().frame(width: 52, height: 52).opacity(core.connected ? 1 : 0.35).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(core.pc.isEmpty ? "Your PC" : core.pc).font(.title3.bold())
                            Text(core.status).font(.subheadline).foregroundStyle(core.connected ? Look.good : Look.dim)
                        }
                    }
                    if let t = core.transfer {
                        ProgressView(value: t.part) { Text("\(t.incoming ? "Receiving" : "Sending") \(t.name)").font(.footnote).lineLimit(1) }
                    }
                }
                Section {
                    row("See and control the PC", "display") { core.remote = true }
                    row("Files on the PC", "folder") { core.browsing = true }
                }
                .disabled(!core.connected)
                Section("Send to the PC") {
                    PhotosPicker(selection: $photos, matching: .any(of: [.images, .videos])) { Label("Photos and videos", systemImage: "photo.on.rectangle") }
                    row("Files", "doc") { picking = true }
                    HStack {
                        Label("What I copied", systemImage: "doc.on.clipboard")
                        Spacer()
                        PasteButton(payloadType: String.self) { s in DispatchQueue.main.async { if let t = s.first { Store.send("Clip", ["text": t]) } } }.labelStyle(.titleOnly).buttonBorderShape(.capsule)
                    }
                }
                .disabled(!core.connected)
                Section {
                    row("Use this camera as the PC's webcam", "web.camera") { Camera.shared.start(front: false) }
                    HStack {
                        Label("Show my screen on the PC", systemImage: "rectangle.on.rectangle")
                        Spacer()
                        Broadcast().frame(width: 44, height: 44)
                    }
                }
                .disabled(!core.connected)
                if !core.received.isEmpty {
                    Section("From the PC") {
                        ForEach(core.received.prefix(50), id: \.self) { u in
                            Button { look = u } label: { Label(u.lastPathComponent, systemImage: icon(u)).lineLimit(1) }
                                .swipeActions { Button("Delete", role: .destructive) { core.remove(u) } }
                                .contextMenu { ShareLink(item: u) }
                        }
                    }
                }
            }
            .listRowBackground(Look.card)
            .scrollContentBackground(.hidden)
            .background(Look.back)
            .navigationTitle("Orbit")
            .toolbar { NavigationLink { Options() } label: { Label("Settings", systemImage: "gearshape") } }
            .quickLookPreview($look)
            .navigationDestination(isPresented: $core.browsing) { Folder(path: "") }
        }
        .fullScreenCover(isPresented: $core.remote) { RemoteScreen().tint(Look.hot) }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.item], allowsMultipleSelection: true) { r in if let f = try? r.get() { core.send(files: f) } }
        .onChange(of: photos) { _, p in
            guard !p.isEmpty else { return }
            photos = []
            Task {
                for i in p {
                    if let f = try? await i.loadTransferable(type: Picked.self) {
                        core.send(files: [f.url])
                        try? FileManager.default.removeItem(at: f.url.deletingLastPathComponent())
                    } else { core.notice = "One of those couldn't be read" }
                }
            }
        }
    }

    private func row(_ t: String, _ i: String, _ go: @escaping () -> Void) -> some View { Button(action: go) { Label(t, systemImage: i) } }

    private func icon(_ u: URL) -> String {
        guard let t = UTType(filenameExtension: u.pathExtension) else { return "doc" }
        return t.conforms(to: .image) ? "photo" : t.conforms(to: .movie) ? "film" : t.conforms(to: .audio) ? "music.note" : "doc"
    }
}

/// A photo or video copied out of the picker, in a folder of its own.
private struct Picked: Transferable {
    let url: URL
    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .item) { f in
            let d = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
            let to = d.appendingPathComponent(f.file.lastPathComponent)
            try FileManager.default.copyItem(at: f.file, to: to)
            return Picked(url: to)
        }
    }
}

/// Apple's own button; only it may start sharing the screen.
private struct Broadcast: UIViewRepresentable {
    func makeUIView(context: Context) -> RPSystemBroadcastPickerView {
        let v = RPSystemBroadcastPickerView(frame: .init(x: 0, y: 0, width: 44, height: 44))
        v.preferredExtension = (Bundle.main.bundleIdentifier ?? "ca.orbit.link") + ".screen"
        v.showsMicrophoneButton = false
        v.subviews.compactMap { $0 as? UIButton }.forEach { $0.imageView?.tintColor = UIColor(Look.hot) }
        return v
    }
    func updateUIView(_: RPSystemBroadcastPickerView, context: Context) {}
}

struct Folder: View {
    let path: String
    @ObservedObject private var core = Core.shared
    @State private var items: [Core.Item]?
    @State private var find = ""

    var body: some View {
        List {
            ForEach((items ?? []).filter { find.isEmpty || $0.name.localizedCaseInsensitiveContains(find) }) { i in
                if i.dir {
                    NavigationLink { Folder(path: i.path) } label: { Label(i.name, systemImage: "folder") }
                } else {
                    Button { Store.send("Fetch", ["path": i.path]) } label: {
                        HStack {
                            Label(i.name, systemImage: "doc")
                            Spacer()
                            Text(i.size, format: .byteCount(style: .file)).font(.footnote).foregroundStyle(Look.dim)
                        }
                    }
                }
            }
            .listRowBackground(Look.card)
            if let t = core.transfer, t.incoming { ProgressView(value: t.part) { Text("Receiving \(t.name)").font(.footnote) }.listRowBackground(Look.card) }
        }
        .overlay { if items == nil { ProgressView() } else if items?.isEmpty == true { Text("Nothing in here").foregroundStyle(Look.dim) } }
        .searchable(text: $find)
        .scrollContentBackground(.hidden)
        .background(Look.back)
        .navigationTitle(path.isEmpty ? "Files on the PC" : (path.split(separator: "\\").last.map(String.init) ?? path))
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { core.browse(path) }
        .onAppear { core.browse(path) }
        .onReceive(core.$folder) { f in if let f, f.path == path { items = f.items } }
    }
}

struct Options: View {
    @ObservedObject private var core = Core.shared
    @AppStorage("stay") private var stay = true
    @AppStorage("savePhotos") private var savePhotos = true
    @State private var copies = Photos.shared.copies
    @State private var sure = false

    var body: some View {
        Form {
            Section {
                Toggle("Stay connected in the background", isOn: $stay)
            } footer: { Text("Plays silence so iOS keeps Orbit running. It doesn't interrupt music, and uses a little battery.") }
            Section {
                Toggle("Copy new photos to the PC", isOn: $copies)
                Toggle("Add pictures from the PC to Photos", isOn: $savePhotos)
            }
            Section {
                Text("In Shortcuts, make an automation for Message, choose Run Immediately, and add Send Message to PC with the sender and message. Texts then reach the PC even when Bluetooth is off.")
                Link("Open Shortcuts", destination: URL(string: "shortcuts://create-automation")!)
            } header: { Text("Messages without Bluetooth") } footer: {
                Text("iOS doesn't let apps read Messages. Over Bluetooth, the PC gets and sends them by itself.")
            }
            Section {
                Link("Permissions", destination: URL(string: UIApplication.openSettingsURLString)!)
                Button("Forget this PC", role: .destructive) { sure = true }
            }
        }
        .scrollContentBackground(.hidden)
        .background(Look.back)
        .navigationTitle("Settings")
        .onChange(of: stay) { _, v in Alive.shared.set(v) }
        .onChange(of: copies) { _, v in Photos.shared.copies = v }
        .confirmationDialog("Forget this PC?", isPresented: $sure, titleVisibility: .visible) { Button("Forget", role: .destructive) { core.forget() } } message: { Text("You can pair again with a new code.") }
    }
}
