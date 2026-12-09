import AppKit
import SwiftUI

/// Az iCloud mentése: minden eredeti fotó és videó (és ha kéred, az iCloud Drive) egy
/// választott mappába vagy meghajtóra, folyamatosan frissítve. A munkát a desktop-app saját
/// kódja végzi (quince-backup): tempózott letöltés, `.part` fájlok, sosem töröl.
struct BackupView: View {
    @Environment(LibraryModel.self) private var library
    @State private var includeDrive = true
    @State private var choosing = false
    @State private var error: String?
    @State private var limitNote: String?
    @State private var showingGone = false

    var body: some View {
        Form {
            Section {
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("settings.backup")).font(.title2).bold()
                    Text(L("settings.backupHint")).foregroundStyle(.secondary)
                }
                .padding(.vertical, 4)
            }

            if let status = library.backup, let folder = status.folder, !folder.isEmpty {
                Section {
                    LabeledContent(L("drive.folder")) {
                        HStack {
                            Text(folder).lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                            Button(L("common.showInFolder")) {
                                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: folder)])
                            }
                        }
                    }
                    LabeledContent(state(status)) {
                        if status.running || status.driveRunning { ProgressView().controlSize(.small) }
                    }
                    if let problem = status.problem {
                        Label(AppModel.message(EngineError.Failed(reason: problem)), systemImage: "exclamationmark.triangle")
                            .foregroundStyle(.orange)
                    }
                    if status.paused {
                        Label(L("mac.pausedNote"), systemImage: "pause.circle").foregroundStyle(.orange)
                    }
                }

                if status.goneItems > 0 {
                    Section {
                        HStack {
                            Label(L("mac.goneCount", [
                                "count": "\(status.goneItems)", "size": sizeText(Int64(status.goneBytes)),
                            ]), systemImage: "trash")
                            .foregroundStyle(.orange)
                            Spacer()
                            Button(L("mac.goneReview")) { showingGone = true }
                        }
                    }
                }

                Section(L("settings.photosInBackup")) {
                    progress(done: Double(status.photosCopied), total: Double(status.photosTotal),
                             text: L("settings.photosCountOfTotal", [
                                 "copied": "\(status.photosCopied)", "total": "\(status.photosTotal)",
                                 "copiedSize": sizeText(status.photosBytes), "totalSize": sizeText(status.photosBytesTotal),
                             ]))
                }

                Section(L("settings.driveInBackup")) {
                    Toggle(L("settings.includeDrive"), isOn: $includeDrive)
                        .onChange(of: includeDrive) { _, on in apply(folder: folder, drive: on) }
                    if status.drive {
                        if status.driveRunning && status.driveFilesTotal == 0 {
                            Text(L("settings.readingDrive")).foregroundStyle(.secondary)
                        } else {
                            progress(done: Double(status.driveFiles), total: Double(status.driveFilesTotal),
                                     text: L("settings.driveFilesOfTotal", [
                                         "copied": "\(status.driveFiles)", "total": "\(status.driveFilesTotal)",
                                         "copiedSize": sizeText(Int64(status.driveBytes)), "totalSize": sizeText(Int64(status.driveBytesTotal)),
                                     ]))
                        }
                        if let note = status.driveNote { Text(note).font(.caption).foregroundStyle(.orange) }
                    }
                }

                Section(L("mac.destTitle")) {
                    Label(L("mac.destSummary", [
                        "mirrors": "\(status.mirrors.count)",
                        "limit": status.limitMbps == 0 ? L("mac.noLimit") : "\(status.limitMbps) MB/s",
                    ]), systemImage: "externaldrive.connected.to.line.below")
                    if let limitNote { Text(limitNote).font(.caption).foregroundStyle(.orange) }
                    if status.mirrors.contains(where: { $0.problem != nil }) {
                        Label(L("mac.destMirrorProblem"), systemImage: "exclamationmark.triangle")
                            .font(.caption).foregroundStyle(.orange)
                    }
                }

                Section {
                    Text(L("mac.backupLayout")).font(.callout).foregroundStyle(.secondary)
                    HStack {
                        Button(L("settings.changeFolder")) { choosing = true }
                        Spacer()
                        Button(L("mac.backupOff"), role: .destructive) { apply(folder: nil, drive: includeDrive) }
                    }
                }
            } else {
                Section {
                    Text(L("mac.backupNotSet"))
                    Toggle(L("settings.includeDrive"), isOn: $includeDrive)
                    Button(L("settings.chooseFolder")) { choosing = true }
                        .buttonStyle(.borderedProminent)
                    Text(L("mac.backupLayout")).font(.callout).foregroundStyle(.secondary)
                }
            }

            if let error {
                Section { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red) }
            }
        }
        .formStyle(.grouped)
        .navigationTitle(L("settings.backupTitle"))
        .sheet(isPresented: $showingGone) { GoneSheet() }
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.folder]) { result in
            if case let .success(url) = result { apply(folder: url.path, drive: includeDrive) }
        }
        .task {
            await library.refreshBackup()
            if let status = library.backup, status.folder?.isEmpty == false { includeDrive = status.drive }
        }
    }

    private func state(_ s: MacBackupStatus) -> String {
        if s.running || s.driveRunning { return L("mac.backupRunning") }
        if s.photosTotal == 0 { return L("mac.backupWaitingSync") }
        return L("mac.backupIdle")
    }

    private func progress(done: Double, total: Double, text: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ProgressView(value: total > 0 ? min(done, total) : 0, total: max(total, 1))
            Text(text).font(.caption).foregroundStyle(.secondary).monospacedDigit()
        }
    }

    private func apply(folder: String?, drive: Bool) {
        let account = library.account
        Task {
            do {
                var status = try await LibraryModel.background { try account.macBackupSet(folder: folder, drive: drive) }
                // Hálózati meghajtóra korlát nélkül ne menjen: alapból 60 MB/s.
                limitNote = nil
                if let folder, status.limitMbps == 0, DestinationsView.onNetwork(folder) {
                    status = try await LibraryModel.background { try account.macBackupSetLimit(mbPerSecond: 60) }
                    limitNote = L("mac.limitAuto")
                }
                library.backup = status
                error = nil
            } catch {
                self.error = AppModel.message(error)
            }
        }
    }
}
