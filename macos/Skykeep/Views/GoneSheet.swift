import AppKit
import SwiftUI

/// Az iCloudban törölt fotók, amelyek még a mentésben vannak: a felhasználó dönt róluk
/// (áthelyezés a „Deleted in iCloud” mappába, megtartás vagy végleges törlés). Magától semmi
/// nem történik.
struct GoneSheet: View {
    @Environment(LibraryModel.self) private var library
    @Environment(\.dismiss) private var dismiss
    @State private var items: [MacGone]?
    @State private var working = false
    @State private var confirmDelete = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(L("mac.goneTitle")).font(.title2).bold()
            Text(L("mac.goneHint")).foregroundStyle(.secondary)

            if let items {
                List(items, id: \.item) { g in
                    HStack {
                        Image(systemName: g.recentlyDeleted ? "trash" : "trash.slash")
                            .foregroundStyle(.secondary)
                        VStack(alignment: .leading) {
                            Text(g.paths.first.map { ($0 as NSString).lastPathComponent } ?? g.item)
                            Text(g.recentlyDeleted ? L("mac.goneRecently") : L("mac.goneForGood"))
                                .font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Text(sizeText(Int64(g.bytes))).monospacedDigit().foregroundStyle(.secondary)
                        Button {
                            reveal(g)
                        } label: {
                            Image(systemName: "magnifyingglass")
                        }
                        .buttonStyle(.borderless)
                        .help(L("common.showInFolder"))
                    }
                }
                .frame(minHeight: 240)
            } else {
                ProgressView().frame(maxWidth: .infinity, minHeight: 240)
            }

            if let error {
                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
            }

            HStack {
                Button(L("mac.goneDelete"), role: .destructive) { confirmDelete = true }
                Spacer()
                Button(L("common.cancel")) { dismiss() }
                Button(L("mac.goneKeep")) { resolve(.keep) }
                Button(L("mac.goneMove")) { resolve(.move) }
                    .buttonStyle(.borderedProminent)
            }
            .disabled(working || (items?.isEmpty ?? true))
        }
        .padding(20)
        .frame(width: 560)
        .confirmationDialog(L("mac.goneDeleteConfirm", ["count": "\(items?.count ?? 0)"]),
                            isPresented: $confirmDelete) {
            Button(L("mac.goneDelete"), role: .destructive) { resolve(.delete) }
        } message: {
            Text(L("mac.goneDeleteWarning"))
        }
        .task { await load() }
    }

    private func load() async {
        let account = library.account
        do {
            items = try await LibraryModel.background { try account.macBackupGone() }
        } catch {
            self.error = AppModel.message(error)
            items = []
        }
    }

    private func reveal(_ g: MacGone) {
        guard let folder = library.backup?.folder, let path = g.paths.first else { return }
        NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: folder).appendingPathComponent(path)])
    }

    private func resolve(_ action: MacGoneAction) {
        let account = library.account
        let ids = (items ?? []).map(\.item)
        working = true
        Task {
            do {
                library.backup = try await LibraryModel.background {
                    try account.macBackupResolveGone(items: ids, action: action)
                }
                dismiss()
            } catch {
                self.error = AppModel.message(error)
            }
            working = false
        }
    }
}
