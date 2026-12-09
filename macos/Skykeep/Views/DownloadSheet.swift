import AppKit
import SwiftUI

/// Kijelölt fotók vagy iCloud Drive-elemek letöltése egy választott mappába, a mentéstől
/// függetlenül (macos/docs/letoltes-terv.md). A fotók eredetiben jönnek, Év/Hónap mappákba vagy
/// egy mappába; ami már a mentésben van, a mentés lemezéről másolódik.
struct DownloadSheet: View {
    enum What { case photos, drive }

    @Environment(LibraryModel.self) private var library
    let what: What
    let ids: [String]
    /// Ami a címben áll: „5 fotó”, egy mappa neve, …
    let title: String
    let close: () -> Void

    @AppStorage("download.folder") private var folder = ""
    @AppStorage("download.yearMonth") private var yearMonth = true
    /// JPG-változat is készüljön (az eredeti mellé).
    @AppStorage("download.jpg") private var jpg = false
    /// A hosszabbik oldal legfeljebb ennyi képpont; 0: eredeti.
    @AppStorage("download.maxPixel") private var maxPixel = 0
    /// Hová: üres = erre a Macre; különben egy tükör útvonala (WebDAV, Google Drive, mappa).
    @AppStorage("download.place") private var place = ""
    /// A mappa a választott helyen.
    @AppStorage("download.placeFolder") private var placeFolder = "Letöltés"
    @State private var places: [MacUploadPlace] = []
    @State private var uploading: MacUploadProgress?
    @State private var uploaded: MacUploadProgress?
    /// A Mégse gombot megnyomták: az átalakítás után nincs feltöltés.
    @State private var stopped = false
    /// Az átalakítás haladása: (kész, összes), amíg fut.
    @State private var converting: (done: Int, total: Int)?
    @State private var converted: (made: Int, failed: Int)?
    @State private var convertStop: PhotoConvert.Stop?
    @State private var choosing = false
    @State private var running = false
    @State private var progress: MacDownloadProgress?
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(L("mac.download.title", ["what": title])).font(.title3).bold()

            Form {
                if !places.isEmpty {
                    Picker(L("mac.download.dest"), selection: $place) {
                        Text(L("mac.download.destMac")).tag("")
                        ForEach(places, id: \.path) { p in
                            Label(p.path, systemImage: p.kind == "folder" ? "externaldrive" : "cloud").tag(p.path)
                        }
                    }
                }
                if remote {
                    LabeledContent(L("mac.download.folderOn")) {
                        TextField("", text: $placeFolder).textFieldStyle(.roundedBorder)
                    }
                } else {
                    LabeledContent(L("mac.download.into")) {
                        HStack {
                            Text(shownFolder).lineLimit(1).truncationMode(.middle)
                            Button(L("mac.download.choose")) { choosing = true }
                        }
                    }
                }
                if what == .photos {
                    Picker(L("mac.download.layout"), selection: $yearMonth) {
                        Text(L("mac.download.yearMonth")).tag(true)
                        Text(L("mac.download.flat")).tag(false)
                    }
                    .pickerStyle(.radioGroup)
                    Picker(L("mac.download.format"), selection: $jpg) {
                        Text(L("mac.download.formatOriginal")).tag(false)
                        Text(L("mac.download.formatJpg")).tag(true)
                    }
                    Picker(L("mac.download.size"), selection: $maxPixel) {
                        Text(L("mac.download.sizeOriginal")).tag(0)
                        Text("4K (3840 px)").tag(3840)
                        Text("2048 px").tag(2048)
                        Text("1024 px").tag(1024)
                    }
                }
            }
            .disabled(running || finished)

            Text(L(what == .photos ? "mac.download.hintPhotos" : "mac.download.hintDrive"))
                .font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if what == .photos && converts {
                Text(L("mac.download.hintConvert"))
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if remote {
                Text(L("mac.download.hintUpload"))
                    .font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let p = progress, running || finished {
                if p.total > 0 {
                    ProgressView(value: Double(p.done + p.failed), total: Double(max(p.total, 1)))
                } else {
                    ProgressView().progressViewStyle(.linear)
                }
                Text(counts(p)).font(.caption).foregroundStyle(.secondary).monospacedDigit()
            }

            if let c = converting {
                ProgressView(value: Double(c.done), total: Double(max(c.total, 1)))
                Text(L("mac.download.converting", ["done": "\(c.done)", "total": "\(c.total)"]))
                    .font(.caption).foregroundStyle(.secondary).monospacedDigit()
            }

            if let u = uploading {
                ProgressView(value: Double(u.done), total: Double(max(u.total, 1)))
                Text(L("mac.download.uploading", ["done": "\(u.done)", "total": "\(u.total)", "bytes": sizeText(Int64(u.bytes))]))
                    .font(.caption).foregroundStyle(.secondary).monospacedDigit()
            }

            if finished, let p = progress {
                Label(outcome(p), systemImage: p.problem == nil && p.failed == 0 && !p.cancelled
                      ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .foregroundStyle(p.problem == nil && p.failed == 0 && !p.cancelled ? .green : .orange)
                if let c = converted {
                    Text(L("mac.download.convertedCount", ["made": "\(c.made)", "failed": "\(c.failed)"]))
                        .font(.callout).foregroundStyle(c.failed == 0 ? Color.secondary : Color.orange)
                }
                if let u = uploaded {
                    Label(uploadOutcome(u), systemImage: u.problem == nil && !u.cancelled
                          ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .foregroundStyle(u.problem == nil && !u.cancelled ? .green : .orange)
                }
            }
            if let error { Text(error).foregroundStyle(.red) }

            HStack {
                if finished, !remote, let into = progress?.into {
                    Button(L("common.showInFolder")) {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: into)])
                    }
                }
                Spacer()
                if running {
                    Button(L("common.cancel")) {
                        library.account.macDownloadCancel()
                        library.account.macUploadCancel()
                        convertStop?.stop()
                        stopped = true
                    }
                } else if finished {
                    Button(L("common.done"), action: close).keyboardShortcut(.defaultAction)
                } else {
                    Button(L("common.cancel"), action: close).keyboardShortcut(.cancelAction)
                    Button(L("mac.download.start"), action: start)
                        .keyboardShortcut(.defaultAction)
                        .disabled(ids.isEmpty)
                }
            }
        }
        .padding(20)
        .frame(width: 500)
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.folder]) { result in
            if case let .success(url) = result { folder = url.path }
        }
        .task {
            let account = library.account
            places = (try? await LibraryModel.background { try account.macUploadPlaces() }) ?? []
            if !place.isEmpty, !places.contains(where: { $0.path == place }) { place = "" }
        }
    }

    /// Egy tükör helyére megy (nem erre a Macre).
    private var remote: Bool { !place.isEmpty && places.contains { $0.path == place } }

    private func uploadOutcome(_ u: MacUploadProgress) -> String {
        if u.cancelled { return L("mac.download.uploadCancelled") }
        if let problem = u.problem { return EngineMessages.localized(problem) }
        return L("mac.download.uploaded", ["place": u.place, "done": "\(u.done)"])
    }

    private var finished: Bool { !running && progress != nil && error == nil }

    /// Készül-e átalakított változat (JPG vagy kisebb méret).
    private var converts: Bool { jpg || maxPixel > 0 }

    /// A választott mappa, vagy alapból a Letöltések.
    private var target: String {
        if !folder.isEmpty, FileManager.default.fileExists(atPath: folder) { return folder }
        return FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask)[0].path
    }

    private var shownFolder: String {
        (target as NSString).abbreviatingWithTildeInPath
    }

    private func counts(_ p: MacDownloadProgress) -> String {
        var text = L("mac.download.counts", ["done": "\(p.done)", "total": "\(p.total)", "bytes": sizeText(Int64(p.bytes))])
        if p.fromBackup > 0 { text += " · " + L("mac.download.fromBackup", ["count": "\(p.fromBackup)"]) }
        if p.failed > 0 { text += " · " + L("mac.download.failedCount", ["count": "\(p.failed)"]) }
        if p.duplicates > 0 { text += " · " + L("mac.download.duplicates", ["count": "\(p.duplicates)"]) }
        return text
    }

    private func outcome(_ p: MacDownloadProgress) -> String {
        if p.cancelled { return L("mac.download.cancelled") }
        if let problem = p.problem { return EngineMessages.localized(problem) }
        if p.failed > 0 { return L("mac.download.doneWithFailed", ["done": "\(p.done)", "failed": "\(p.failed)"]) }
        return L("mac.download.done", ["done": "\(p.done)"])
    }

    /// Az összegyűjtött fájlok feltöltése a választott helyre, félmásodperces haladással.
    private func upload(_ account: Account, place: String, folder: String) async {
        let poll = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(500))
                let u = account.macUploadProgress()
                if u.running { uploading = u }
            }
        }
        do {
            uploaded = try await LibraryModel.background { try account.macUpload(place: place, into: folder) }
        } catch {
            self.error = AppModel.message(error)
        }
        poll.cancel()
        uploading = nil
    }

    /// A letöltött fotók átalakítása, egyenként, a háttérben.
    private func convert(_ files: [String], jpg: Bool, maxPixel: Int) async {
        let stop = PhotoConvert.Stop()
        convertStop = stop
        converting = (0, files.count)
        var made = 0, failed = 0
        for (i, file) in files.enumerated() {
            if stop.isStopped { break }
            let outcome = await Task.detached(priority: .utility) {
                PhotoConvert.convert(file, jpg: jpg, maxPixel: maxPixel)
            }.value
            switch outcome {
            case .made: made += 1
            case .failed: failed += 1
            case .skipped: break
            }
            converting = (i + 1, files.count)
        }
        converting = nil
        convertStop = nil
        converted = (made, failed)
    }

    private func start() {
        let account = library.account
        let ids = ids
        let remote = remote
        let place = place
        let placeFolder = placeFolder
        let localInto = target
        let what = what
        let layout: MacDownloadLayout = yearMonth ? .yearMonth : .flat
        let jpg = what == .photos && jpg
        let maxPixel = what == .photos ? maxPixel : 0
        running = true
        error = nil
        progress = nil
        converted = nil
        uploaded = nil
        stopped = false
        // A haladás félmásodpercenként, amíg a letöltés fut.
        let poll = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(500))
                let p = account.macDownloadProgress()
                if p.running { progress = p }
            }
        }
        Task {
            do {
                let into = remote ? try await LibraryModel.background { try account.macUploadStaging() } : localInto
                progress = try await LibraryModel.background {
                    switch what {
                    case .photos: try account.macDownloadPhotos(ids: ids, into: into, layout: layout)
                    case .drive: try account.macDownloadDrive(ids: ids, into: into)
                    }
                }
            } catch {
                self.error = AppModel.message(error)
            }
            poll.cancel()
            if let p = progress, !p.cancelled, jpg || maxPixel > 0, !p.saved.isEmpty {
                await convert(p.saved, jpg: jpg, maxPixel: maxPixel)
            }
            if remote, !stopped, error == nil, let p = progress, !p.cancelled, p.problem == nil {
                await upload(account, place: place, folder: placeFolder)
            }
            running = false
        }
    }
}
