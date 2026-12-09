import AppKit
import SwiftUI

/// Egyszeri másolat mindenről, bármely app által megnyitható formátumban: Jegyzetek
/// Markdownban, Emlékeztetők és Naptár iCalendarban, Kontaktok vCardban és CSV-ben, a Macen
/// tárolt Drive-fájlok. A munkát a desktop-app saját kódja végzi (quince-backup).
struct ExportView: View {
    @Environment(LibraryModel.self) private var library
    @State private var choosing = false
    @State private var running = false
    @State private var progress: Progress?
    @State private var summary: MacExportSummary?
    @State private var error: String?

    struct Progress: Equatable {
        var service: String
        var step: UInt32
        var steps: UInt32
        var done: UInt64
        var total: UInt64
    }

    var body: some View {
        Form {
            Section {
                VStack(alignment: .leading, spacing: 6) {
                    Text(L("settings.exportCopy")).font(.title2).bold()
                    Text(L("settings.exportCopyHint")).foregroundStyle(.secondary)
                }
                .padding(.vertical, 4)
                Label(L("mac.exportNoPhotos"), systemImage: "photo.on.rectangle").foregroundStyle(.secondary)
                Label(L("mac.driveFilesNotHere"), systemImage: "icloud").foregroundStyle(.secondary)
            }

            Section {
                if running {
                    VStack(alignment: .leading, spacing: 6) {
                        if let p = progress {
                            Text(L("mac.exportRunning", ["service": serviceName(p.service)]))
                            ProgressView(value: Double(p.step - 1) + (p.total > 0 ? Double(p.done) / Double(p.total) : 0),
                                         total: Double(max(p.steps, 1)))
                            Text(L("settings.exportProgressCount", ["done": "\(p.done)", "total": "\(p.total)"]))
                                .font(.caption).foregroundStyle(.secondary).monospacedDigit()
                        } else {
                            ProgressView().controlSize(.small)
                        }
                    }
                    Button(L("common.cancel")) { library.account.macExportCancel() }
                } else {
                    Button(L("mac.exportStart")) { choosing = true }
                        .buttonStyle(.borderedProminent)
                }
            }

            if let summary {
                Section {
                    Label(L("settings.exportedTo", ["folder": summary.path]), systemImage: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                    Text(L("mac.exportSummary", [
                        "notes": "\(summary.notes)", "reminders": "\(summary.reminders)", "contacts": "\(summary.contacts)",
                        "events": "\(summary.events)", "files": "\(summary.driveFiles)",
                    ]))
                    Button(L("common.showInFolder")) {
                        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: summary.path)])
                    }
                }
            }

            if let error {
                Section { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red) }
            }
        }
        .formStyle(.grouped)
        .navigationTitle(L("settings.exportCopy"))
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.folder]) { result in
            if case let .success(url) = result { start(into: url.path) }
        }
    }

    private func serviceName(_ service: String) -> String {
        switch service {
        case "notes": L("sidebar.notes")
        case "reminders": L("sidebar.reminders")
        case "contacts": L("sidebar.contacts")
        case "calendar": L("sidebar.calendar")
        case "drive": L("settings.icloudDrive")
        case "photos": L("sidebar.photos")
        default: service
        }
    }

    private func start(into folder: String) {
        let account = library.account
        let relay = ExportRelay { p in progress = p }
        running = true
        progress = nil
        summary = nil
        error = nil
        Task {
            do {
                summary = try await LibraryModel.background { try account.macExport(dest: folder, listener: relay) }
            } catch {
                let message = AppModel.message(error)
                self.error = message == "Export cancelled." ? L("settings.exportCancelled") : message
            }
            running = false
        }
    }
}

/// Az export haladása a motorból a fő szálra.
private final class ExportRelay: ExportListener, @unchecked Sendable {
    private let tell: @MainActor (ExportView.Progress) -> Void

    init(_ tell: @escaping @MainActor (ExportView.Progress) -> Void) { self.tell = tell }

    func progress(service: String, step: UInt32, steps: UInt32, done: UInt64, total: UInt64) {
        let p = ExportView.Progress(service: service, step: step, steps: steps, done: done, total: total)
        Task { @MainActor in tell(p) }
    }
}
