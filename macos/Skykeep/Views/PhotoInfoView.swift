import AppKit
import ImageIO
import SwiftUI

/// Egy fotó minden ismert adata (Információ panel): a fájl, a dátumok, a fényképező (a mentett
/// fájl EXIF-adataiból, internet nélkül), a hely, a képaláírás, az iCloud-állapot és a mentés.
/// Felugró ablakként (jobb klikk / ⌘I) és a nagy nézet oldalsávjában is ez jelenik meg.
struct PhotoInfoView: View {
    @Environment(LibraryModel.self) private var library
    let id: String
    @State private var info: MacPhotoInfo?
    @State private var camera: [(String, String)] = []
    @State private var loaded = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if let info {
                    content(info)
                } else if loaded {
                    Text(L("mac.info.none")).foregroundStyle(.secondary)
                } else {
                    ProgressView()
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(width: 330)
        .frame(minHeight: 200, maxHeight: 620)
        .task(id: id) { await load() }
    }

    @ViewBuilder
    private func content(_ i: MacPhotoInfo) -> some View {
        Text(i.filename ?? i.id).font(.headline).textSelection(.enabled)

        section(L("mac.info.file")) {
            row(L("mac.info.type"), typeText(i))
            if let size = i.size { row(L("mac.info.size"), sizeText(size)) }
            if i.width > 0, i.height > 0 {
                row(L("mac.info.dimensions"), dimensions(i))
            }
            if let d = i.duration, d > 0 { row(L("mac.info.duration"), durationText(d)) }
            if let live = i.liveSize { row(L("mac.info.liveVideo"), sizeText(live)) }
            if i.burstCount > 1 { row(L("mac.info.burst"), L("mac.info.burstOf", ["count": "\(i.burstCount)"])) }
        }

        section(L("mac.info.dates")) {
            row(L("mac.info.taken"), Date(unix: i.takenAt).shown(date: .long, time: .standard))
            if let added = i.addedAt { row(L("mac.info.added"), Date(unix: added).shown(date: .long)) }
        }

        if i.kind != "video" {
            section(L("mac.info.camera")) {
                if camera.isEmpty {
                    Text(L(i.backedUp.isEmpty ? "mac.info.cameraNotBacked" : "mac.info.cameraNone"))
                        .font(.caption).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    ForEach(camera, id: \.0) { row($0.0, $0.1) }
                }
            }
        }

        if let lat = i.latitude, let lon = i.longitude {
            section(L("mac.info.place")) {
                row(L("mac.info.coordinates"), String(format: "%.5f, %.5f", lat, lon))
                Button(L("mac.info.openMap")) {
                    if let url = URL(string: "maps://?ll=\(lat),\(lon)&q=\(lat),\(lon)") {
                        NSWorkspace.shared.open(url)
                    }
                }
                .buttonStyle(.link)
            }
        }

        if i.title != nil || i.caption != nil || !i.keywords.isEmpty {
            section(L("mac.info.notes")) {
                if let t = i.title, !t.isEmpty { row(L("mac.info.titleField"), t) }
                if let c = i.caption, !c.isEmpty { row(L("mac.info.caption"), c) }
                if !i.keywords.isEmpty { row(L("mac.info.keywords"), i.keywords.joined(separator: ", ")) }
            }
        }

        section("iCloud") {
            row(L("mac.info.status"), statusText(i))
            if i.favorite { row(L("mac.info.favorite"), "♥︎") }
            if i.otherCopies > 0 {
                Label(L("mac.info.copies", ["count": "\(i.otherCopies)"]), systemImage: "square.on.square")
                    .font(.callout).foregroundStyle(.orange)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }

        section(L("mac.info.backup")) {
            if let file = original(i) {
                row(L("mac.info.inBackup"), file.path)
                if let url = backupURL(file.path) {
                    Button(L("common.showInFolder")) { NSWorkspace.shared.activateFileViewerSelecting([url]) }
                        .buttonStyle(.link)
                } else {
                    Text(L("mac.info.driveOff")).font(.caption).foregroundStyle(.secondary)
                }
            } else {
                Text(L("mac.info.notInBackup")).foregroundStyle(.secondary)
            }
        }
    }

    // MARK: - Építőelemek

    private func section<Content: View>(_ title: String, @ViewBuilder _ content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title).font(.subheadline).bold().foregroundStyle(.secondary)
            content()
        }
    }

    private func row(_ label: String, _ value: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(label).foregroundStyle(.secondary).frame(width: 110, alignment: .leading)
            Text(value).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .font(.callout)
    }

    // MARK: - Szövegek

    private func typeText(_ i: MacPhotoInfo) -> String {
        let ext = (i.filename as NSString?)?.pathExtension.uppercased() ?? ""
        let kind = L(i.kind == "video" ? "mac.info.kindVideo" : i.kind == "live" ? "mac.info.kindLive" : "mac.info.kindImage")
        return ext.isEmpty ? kind : "\(ext) · \(kind)"
    }

    private func dimensions(_ i: MacPhotoInfo) -> String {
        let mp = Double(i.width * i.height) / 1_000_000
        let px = "\(i.width) × \(i.height)"
        return i.kind == "video" ? px : px + String(format: " · %.1f MP", mp)
    }

    private func durationText(_ seconds: Double) -> String {
        let s = Int(seconds.rounded())
        return s >= 3600
            ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60)
            : String(format: "%d:%02d", s / 60, s % 60)
    }

    private func statusText(_ i: MacPhotoInfo) -> String {
        if i.deleted {
            if let until = i.expungeAt {
                return L("mac.info.deletedUntil", ["date": Date(unix: until).shown(date: .long, time: .omitted)])
            }
            return L("mac.info.deleted")
        }
        return L(i.hidden ? "mac.info.hidden" : "mac.info.active")
    }

    // MARK: - Mentés és EXIF

    private func original(_ i: MacPhotoInfo) -> MacBackedUp? {
        i.backedUp.first { $0.part == "original" }
    }

    private func backupURL(_ path: String) -> URL? {
        guard let folder = library.backup?.folder, !folder.isEmpty else { return nil }
        let url = URL(fileURLWithPath: folder).appendingPathComponent(path)
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }

    private func load() async {
        let account = library.account
        let id = id
        info = try? await LibraryModel.background { try account.macPhotoInfo(id: id) }
        loaded = true
        if let info, info.kind != "video", let file = original(info), let url = backupURL(file.path) {
            camera = await Task.detached(priority: .utility) { Self.exif(url) }.value
        } else {
            camera = []
        }
    }

    /// A fényképező adatai a fájlból (ImageIO): típus, objektív, rekesz, záridő, ISO,
    /// gyújtótáv, színprofil, színmélység. Ami nincs a fájlban, kimarad.
    nonisolated static func exif(_ url: URL) -> [(String, String)] {
        guard let source = CGImageSourceCreateWithURL(url as CFURL, nil),
              let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        else { return [] }
        let tiff = props[kCGImagePropertyTIFFDictionary] as? [CFString: Any] ?? [:]
        let exif = props[kCGImagePropertyExifDictionary] as? [CFString: Any] ?? [:]
        let aux = props[kCGImagePropertyExifAuxDictionary] as? [CFString: Any] ?? [:]
        var out: [(String, String)] = []
        let make = (tiff[kCGImagePropertyTIFFMake] as? String)?.trimmingCharacters(in: .whitespaces)
        let model = (tiff[kCGImagePropertyTIFFModel] as? String)?.trimmingCharacters(in: .whitespaces)
        if let model {
            let shown = make.map { model.hasPrefix($0) ? model : "\($0) \(model)" } ?? model
            out.append((L("mac.info.model"), shown))
        }
        if let lens = (exif[kCGImagePropertyExifLensModel] as? String) ?? (aux[kCGImagePropertyExifAuxLensModel] as? String) {
            out.append((L("mac.info.lens"), lens))
        }
        if let f = exif[kCGImagePropertyExifFNumber] as? Double {
            out.append((L("mac.info.aperture"), String(format: "ƒ/%.1f", f)))
        }
        if let t = exif[kCGImagePropertyExifExposureTime] as? Double, t > 0 {
            out.append((L("mac.info.exposure"), t >= 1 ? String(format: "%.1f s", t) : "1/\(Int((1 / t).rounded())) s"))
        }
        if let iso = (exif[kCGImagePropertyExifISOSpeedRatings] as? [Int])?.first {
            out.append(("ISO", "\(iso)"))
        }
        if let focal = exif[kCGImagePropertyExifFocalLength] as? Double {
            var text = String(format: "%.1f mm", focal)
            if let eq = exif[kCGImagePropertyExifFocalLenIn35mmFilm] as? Int { text += " (\(eq) mm)" }
            out.append((L("mac.info.focal"), text))
        }
        if let profile = props[kCGImagePropertyProfileName] as? String {
            out.append((L("mac.info.profile"), profile))
        }
        if let depth = props[kCGImagePropertyDepth] as? Int {
            out.append((L("mac.info.depth"), "\(depth) bit"))
        }
        return out
    }
}
