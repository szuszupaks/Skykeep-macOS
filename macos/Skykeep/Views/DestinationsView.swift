import AppKit
import SwiftUI

/// Mentési célok: minden hely egy listában, ahová a mentés kerül. A fő mentési mappa (ide
/// töltődik le az iCloudból), és a tükrök (a fő mappa másolata, pl. NAS, második meghajtó).
/// Mindegyiknél: szabad hely, állapot, saját sebességkorlát, megjelenítés a Finderben.
struct DestinationsView: View {
    @Environment(LibraryModel.self) private var library
    @State private var choosing = false
    /// A mappaválasztó új tükörnek szól, nem a fő mappának.
    @State private var choosingMirror = false
    @State private var error: String?
    @State private var note: String?
    /// Szabad hely kötetenként, útvonal szerint (a hálózati kötet lekérdezése lassú lehet).
    @State private var free: [String: Int64] = [:]
    @State private var addingDav = false
    @State private var addingGDrive = false
    /// A tükör, amelynek a takarítása nyitva van.
    @State private var cleaning: MacMirrorStatus?

    static let limits: [UInt32] = [0, 20, 40, 60, 100, 200]

    var body: some View {
        Form {
            Section {
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("mac.destTitle")).font(.title2).bold()
                    Text(L("mac.destHint")).foregroundStyle(.secondary)
                }
                .padding(.vertical, 4)
            }

            if let status = library.backup, let folder = status.folder, !folder.isEmpty {
                Section(L("mac.destMain")) {
                    target(path: folder, symbol: "externaldrive.fill.badge.icloud",
                           running: status.running || status.driveRunning,
                           problem: status.problem,
                           limit: status.limitMbps, setLimit: setMainLimit,
                           switchLabel: L("mac.switchDownload"), on: !status.paused, setOn: setDownloading)
                    HStack {
                        Button(L("settings.changeFolder")) { choosingMirror = false; choosing = true }
                        Spacer()
                    }
                    if let note { Text(note).font(.caption).foregroundStyle(.orange) }
                }

                Section(L("mac.mirrors")) {
                    Text(L("mac.mirrorsHint")).font(.callout).foregroundStyle(.secondary)
                    ForEach(status.mirrors, id: \.path) { m in
                        VStack(alignment: .leading, spacing: 6) {
                            target(path: m.path,
                                   symbol: m.gdriveClientId != nil ? "icloud.and.arrow.up"
                                       : m.webdavUser != nil ? "server.rack" : "externaldrive.connected.to.line.below",
                                   running: m.running, problem: m.problem,
                                   limit: m.limitMbps,
                                   setLimit: { mb in
                                       saveMirrors(status.mirrors.map {
                                           Self.mirror($0, limit: $0.path == m.path ? mb : nil)
                                       })
                                   },
                                   switchLabel: L("mac.switchCopy"), on: m.enabled,
                                   setOn: { on in
                                       saveMirrors(status.mirrors.map {
                                           Self.mirror($0, enabled: $0.path == m.path ? on : nil)
                                       })
                                   },
                                   remove: {
                                       saveMirrors(status.mirrors.filter { $0.path != m.path }.map { Self.mirror($0) })
                                   })
                            if m.filesTotal > 0 {
                                ProgressView(value: Double(min(m.files, m.filesTotal)), total: Double(max(m.filesTotal, 1)))
                                Text(L("mac.mirrorProgress", [
                                    "copied": "\(m.files)", "total": "\(m.filesTotal)",
                                    "copiedSize": sizeText(Int64(m.bytes)), "totalSize": sizeText(Int64(m.bytesTotal)),
                                ])).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                            }
                            HStack {
                                Spacer()
                                Button(L("mac.clean.button")) { cleaning = m }
                                    .disabled(m.running)
                                    .help(L("mac.clean.buttonHint"))
                            }
                        }
                        .padding(.vertical, 2)
                    }
                    HStack {
                        Menu(L("mac.mirrorAdd")) {
                            Button(L("mac.addFolder")) { choosingMirror = true; choosing = true }
                            Button(L("mac.addWebdav")) { addingDav = true }
                            Button(L("mac.addGoogle")) { addingGDrive = true }
                        }
                        .fixedSize()
                        Spacer()
                        if !status.mirrors.isEmpty {
                            Button(L("mac.destCheckNow")) {
                                saveMirrors(status.mirrors.map { Self.mirror($0) })
                            }
                            .disabled(status.running)
                            .help(L("mac.destCheckNowHint"))
                        }
                    }
                }

            } else {
                Section {
                    Text(L("mac.destNoMain"))
                    Button(L("settings.chooseFolder")) { choosingMirror = false; choosing = true }
                        .buttonStyle(.borderedProminent)
                }
            }

            if let error {
                Section { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red) }
            }
        }
        .formStyle(.grouped)
        .navigationTitle(L("mac.destTitle"))
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.folder]) { result in
            guard case let .success(url) = result else { return }
            if choosingMirror { addMirror(url.path) } else { setMain(url.path) }
        }
        .sheet(isPresented: $addingGDrive) {
            GDriveSheet { new in
                saveMirrors((library.backup?.mirrors ?? []).map { Self.mirror($0) } + [new])
            }
        }
        .sheet(isPresented: Binding(get: { cleaning != nil }, set: { if !$0 { cleaning = nil } })) {
            if let m = cleaning {
                MirrorCleanSheet(place: m.path, isDrive: m.gdriveClientId != nil)
            }
        }
        .sheet(isPresented: $addingDav) {
            WebDavSheet { new in
                saveMirrors((library.backup?.mirrors ?? []).map { Self.mirror($0) } + [new])
            }
        }
        .task { await library.refreshBackup() }
        .task(id: paths) { await measure() }
    }

    /// Egy cél sora: mappa, szabad hely, állapot, korlát, Finder, (tükörnél) eltávolítás.
    private func target(path: String, symbol: String, running: Bool, problem: String?,
                        limit: UInt32, setLimit: @escaping (UInt32) -> Void,
                        switchLabel: String, on: Bool, setOn: @escaping (Bool) -> Void,
                        remove: (() -> Void)? = nil) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                // A cél kapcsolója: kikapcsolva oda semmi nem megy.
                Toggle(switchLabel, isOn: Binding(get: { on }, set: setOn))
                    .toggleStyle(.switch)
                    .labelsHidden()
                    .help(switchLabel)
                Image(systemName: symbol)
                    .foregroundStyle(on ? .primary : .secondary)
                VStack(alignment: .leading, spacing: 2) {
                    Text(path).lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                    Text(on ? freeText(path) : L("mac.switchedOff")).font(.caption)
                        .foregroundStyle(on ? Color.secondary : Color.orange)
                }
                .opacity(on ? 1 : 0.6)
                if running { ProgressView().controlSize(.small) }
                Spacer()
                Picker("", selection: Binding(get: { limit }, set: setLimit)) {
                    ForEach(Self.limits, id: \.self) { mb in
                        Text(mb == 0 ? L("mac.noLimit") : "\(mb) MB/s").tag(mb)
                    }
                }
                .labelsHidden()
                .fixedSize()
                .help(L("mac.speedLimit"))
                if path.hasPrefix("/") {
                    Button {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
                    } label: {
                        Image(systemName: "magnifyingglass")
                    }
                    .buttonStyle(.borderless)
                    .help(L("common.showInFolder"))
                }
                if let remove {
                    Button(L("mac.mirrorRemove"), role: .destructive, action: remove)
                }
            }
            if let problem {
                Label(AppModel.message(EngineError.Failed(reason: problem)), systemImage: "exclamationmark.triangle")
                    .font(.caption).foregroundStyle(.orange)
            }
        }
    }

    private var paths: [String] {
        guard let s = library.backup, let f = s.folder, !f.isEmpty else { return [] }
        return [f] + s.mirrors.map(\.path)
    }

    private func freeText(_ path: String) -> String {
        if path.hasPrefix("https://") { return L("mac.destServer") }
        if !path.hasPrefix("/") { return L("mac.destCloudPlace") }
        guard let bytes = free[path] else {
            return FileManager.default.fileExists(atPath: path) ? "…" : L("mac.destOffline")
        }
        return L("mac.destFree", ["size": sizeText(bytes)])
    }

    /// Szabad hely minden célon, a főszálon kívül (egy NAS válasza lassú lehet).
    private func measure() async {
        let list = paths
        let found = await Task.detached { () -> [String: Int64] in
            var out: [String: Int64] = [:]
            for p in list {
                let url = URL(fileURLWithPath: p)
                if let v = try? url.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]),
                   let n = v.volumeAvailableCapacityForImportantUsage, n > 0 {
                    out[p] = n
                } else if let v = try? url.resourceValues(forKeys: [.volumeAvailableCapacityKey]),
                          let n = v.volumeAvailableCapacity {
                    out[p] = Int64(n)
                }
            }
            return out
        }.value
        free = found
    }

    /// Hálózati köteten van-e a mappa (pl. SMB-vel csatlakoztatott NAS).
    static func onNetwork(_ path: String) -> Bool {
        let values = try? URL(fileURLWithPath: path).resourceValues(forKeys: [.volumeIsLocalKey])
        return values?.volumeIsLocal == false
    }

    private func setMainLimit(_ mb: UInt32) {
        let account = library.account
        note = nil
        Task {
            do {
                library.backup = try await LibraryModel.background { try account.macBackupSetLimit(mbPerSecond: mb) }
                error = nil
            } catch {
                self.error = AppModel.message(error)
            }
        }
    }

    /// Új fő mappa; az iCloud Drive beállítása marad, hálózati meghajtón alapból 60 MB/s.
    private func setMain(_ path: String) {
        let account = library.account
        let drive = library.backup?.drive ?? true
        Task {
            do {
                var status = try await LibraryModel.background { try account.macBackupSet(folder: path, drive: drive) }
                note = nil
                if status.limitMbps == 0, Self.onNetwork(path) {
                    status = try await LibraryModel.background { try account.macBackupSetLimit(mbPerSecond: 60) }
                    note = L("mac.limitAuto")
                }
                library.backup = status
                error = nil
            } catch {
                self.error = AppModel.message(error)
            }
        }
    }

    /// Egy tükör, ahogy újra elmenthető (a WebDAV-adatok is megmaradnak); `limit` új korlát.
    static func mirror(_ s: MacMirrorStatus, limit: UInt32? = nil, enabled: Bool? = nil) -> MacMirror {
        MacMirror(path: s.path, limitMbps: limit ?? s.limitMbps, webdavUser: s.webdavUser,
                  webdavLocal: s.webdavLocal, gdriveClientId: s.gdriveClientId, enabled: enabled ?? s.enabled)
    }

    /// A fő mappa kapcsolója: letöltés az iCloudból be/ki (a tükrök ettől függetlenek).
    private func setDownloading(_ on: Bool) {
        let account = library.account
        Task {
            do {
                library.backup = try await LibraryModel.background { try account.macBackupSetPaused(paused: !on) }
                error = nil
            } catch {
                self.error = AppModel.message(error)
            }
        }
    }

    /// Új mappa-tükör: hálózati köteten alapból 60 MB/s.
    private func addMirror(_ path: String) {
        let current = (library.backup?.mirrors ?? []).map { Self.mirror($0) }
        saveMirrors(current + [MacMirror(path: path, limitMbps: Self.onNetwork(path) ? 60 : 0,
                                         webdavUser: nil, webdavLocal: nil, gdriveClientId: nil, enabled: true)])
    }

    private func saveMirrors(_ mirrors: [MacMirror]) {
        let account = library.account
        Task {
            do {
                library.backup = try await LibraryModel.background { try account.macBackupSetMirrors(mirrors: mirrors) }
                error = nil
            } catch {
                self.error = AppModel.message(error)
            }
        }
    }
}
