import ImageIO
import Photos
import UIKit
import UniformTypeIdentifiers

/// The photo library, for the PC's Photos page and for copying new ones over.
@MainActor
final class Photos: NSObject, PHPhotoLibraryChangeObserver {
    static let shared = Photos()
    private var all: PHFetchResult<PHAsset>?
    private var watching = false
    private let thumbs = PHCachingImageManager()

    var copies: Bool {
        get { Store.shared.bool(forKey: "copyPhotos") }
        set {
            Store.shared.set(newValue, forKey: "copyPhotos")
            // From now on, not the whole library.
            if newValue { Store.shared.set(Date(), forKey: "copiedTo") }
            sync()
        }
    }

    private func allowed() async -> Bool {
        let s = await PHPhotoLibrary.requestAuthorization(for: .readWrite)
        guard s == .authorized || s == .limited else { return false }
        if !watching {
            watching = true
            PHPhotoLibrary.shared().register(self)
        }
        return true
    }

    private func fetch() -> PHFetchResult<PHAsset> {
        if let all { return all }
        let o = PHFetchOptions()
        o.sortDescriptors = [.init(key: "creationDate", ascending: false)]
        let r = PHAsset.fetchAssets(with: o)
        all = r
        return r
    }

    nonisolated func photoLibraryDidChange(_: PHChange) {
        Task { @MainActor in
            all = nil
            sync()
        }
    }

    func page(_ offset: Int) {
        Task {
            guard await allowed() else {
                Store.send("Error", ["text": "Allow photos for Orbit in the iPhone's Settings"])
                return _ = Store.send("Photos", ["items": [], "offset": offset])
            }
            if offset == 0 { all = nil }
            let r = fetch()
            let items = (offset..<min(offset + 60, max(r.count, offset))).map { i -> [String: Any] in
                let a = r.object(at: i)
                let name = PHAssetResource.assetResources(for: a).first?.originalFilename ?? "photo"
                return ["id": a.localIdentifier, "name": name, "time": Int((a.creationDate?.timeIntervalSince1970 ?? 0) * 1000), "secs": Int(a.duration.rounded())]
            }
            Store.send("Photos", ["items": items, "offset": offset])
        }
    }

    private func asset(_ id: String) -> PHAsset? { PHAsset.fetchAssets(withLocalIdentifiers: [id], options: nil).firstObject }

    func thumb(_ id: String) {
        guard let a = asset(id) else { return }
        let o = PHImageRequestOptions()
        (o.deliveryMode, o.resizeMode, o.isNetworkAccessAllowed) = (.highQualityFormat, .fast, true)
        thumbs.requestImage(for: a, targetSize: .init(width: 300, height: 300), contentMode: .aspectFill, options: o) { i, _ in
            guard let j = i?.jpegData(compressionQuality: 0.75) else { return }
            Store.send("Thumb", ["id": id, "jpg": j.base64EncodedString()])
        }
    }

    func send(_ id: String) {
        guard let a = asset(id) else { return }
        Task { if await !copy(a) { Store.send("Error", ["text": "The iPhone couldn't read that photo"]) } }
    }

    /// Sends the full picture, as edited. HEIC becomes JPEG, which every
    /// Windows program opens.
    private func copy(_ a: PHAsset) async -> Bool {
        let parts = PHAssetResource.assetResources(for: a)
        let want: [PHAssetResourceType] = a.mediaType == .video ? [.fullSizeVideo, .video] : [.fullSizePhoto, .photo]
        guard let r = want.lazy.compactMap({ t in parts.first { $0.type == t } }).first else { return false }
        // An edited photo is stored as "FullSizeRender"; keep its real name.
        let stem = ((parts.first?.originalFilename ?? "photo") as NSString).deletingPathExtension
        var ext = (r.originalFilename as NSString).pathExtension
        var tmp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: tmp) }
        let o = PHAssetResourceRequestOptions()
        o.isNetworkAccessAllowed = true
        guard (try? await PHAssetResourceManager.default().writeData(for: r, toFile: tmp, options: o)) != nil else { return false }
        if UTType(r.uniformTypeIdentifier)?.conforms(to: .heic) == true || UTType(r.uniformTypeIdentifier)?.conforms(to: .heif) == true {
            let jpg = tmp.appendingPathExtension("jpg")
            let from = tmp
            let ok = await Task.detached { () -> Bool in
                guard let s = CGImageSourceCreateWithURL(from as CFURL, nil), let d = CGImageDestinationCreateWithURL(jpg as CFURL, UTType.jpeg.identifier as CFString, 1, nil) else { return false }
                CGImageDestinationAddImageFromSource(d, s, 0, [kCGImageDestinationLossyCompressionQuality: 0.92] as CFDictionary)
                return CGImageDestinationFinalize(d)
            }.value
            if ok {
                try? FileManager.default.removeItem(at: tmp)
                (tmp, ext) = (jpg, "jpg")
            }
        }
        return orbit_send_file(tmp.path, "\(stem).\(ext)")
    }

    private var syncing = false

    /// Copies photos taken since the last time.
    func sync() {
        guard copies, Core.shared.connected, !syncing else { return }
        syncing = true
        Task {
            defer { syncing = false }
            guard await allowed() else { return }
            let o = PHFetchOptions()
            o.predicate = NSPredicate(format: "creationDate > %@", (Store.shared.object(forKey: "copiedTo") as? Date ?? Date()) as NSDate)
            o.sortDescriptors = [.init(key: "creationDate", ascending: true)]
            let new = PHAsset.fetchAssets(with: o)
            for i in 0..<new.count {
                let a = new.object(at: i)
                guard Core.shared.connected, await copy(a) else { return }
                Store.shared.set(a.creationDate, forKey: "copiedTo")
            }
        }
    }

    /// Puts a picture or film from the PC into the library too.
    func add(_ u: URL, if on: Bool) {
        guard on, let t = UTType(filenameExtension: u.pathExtension), t.conforms(to: .image) || t.conforms(to: .movie) else { return }
        Task {
        // Asked once for everything, rather than again just for adding.
        guard await allowed() else { return }
        PHPhotoLibrary.shared().performChanges {
            _ = t.conforms(to: .movie) ? PHAssetChangeRequest.creationRequestForAssetFromVideo(atFileURL: u) : PHAssetChangeRequest.creationRequestForAssetFromImage(atFileURL: u)
        } completionHandler: { _, _ in }
        }
    }
}
