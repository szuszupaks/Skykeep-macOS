import SwiftUI

/// iCloud Drive, csak olvasásra: mappák bejárása, név, dátum és méret szerint.
struct DriveView: View {
    @Environment(LibraryModel.self) private var library
    /// A megnyitott mappák útja: (azonosító, név).
    @State private var path: [(id: String, name: String)] = []
    @State private var items: [DItem] = []
    @State private var loading = false
    @State private var error: String?
    @State private var order = [KeyPathComparator(\Row.name)]
    /// A kijelölt sorok (⌘ és Shift többet jelöl), és a letöltésre kértek.
    @State private var selected: Set<String> = []
    @State private var downloading: DownloadSet?

    struct Row: Identifiable {
        let item: DItem
        var id: String { item.id }
        var name: String { item.name }
        var modified: Int64 { item.modifiedAt ?? 0 }
        var size: Int64 { item.size ?? -1 }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 4) {
                Button { open(at: 0) } label: { Label(L("drive.icloudDrive"), systemImage: "icloud") }
                    .buttonStyle(.link)
                ForEach(Array(path.enumerated()), id: \.offset) { i, folder in
                    Image(systemName: "chevron.right").font(.caption).foregroundStyle(.secondary)
                    Button(folder.name) { open(at: i + 1) }.buttonStyle(.link)
                }
                Spacer()
                if loading { ProgressView().controlSize(.small) }
            }
            .padding(8)
            Divider()
            if let error {
                ContentUnavailableView(L("common.error"), systemImage: "exclamationmark.triangle", description: Text(error))
            } else if items.isEmpty && !loading {
                ContentUnavailableView(L("drive.emptyFolder"), systemImage: "folder")
            } else {
                Table(rows, selection: $selected, sortOrder: $order) {
                    TableColumn(L("drive.sort.name"), value: \.name) { row in
                        Label(row.item.name, systemImage: row.item.folder ? "folder.fill" : "doc")
                    }
                    TableColumn(L("drive.sort.date"), value: \.modified) { row in
                        Text(row.item.modifiedAt.map { Date(unix: $0).shown() } ?? "–")
                    }
                    .width(min: 120, ideal: 160)
                    TableColumn(L("drive.sort.size"), value: \.size) { row in
                        Text(row.item.folder ? (row.item.children.map { L("drive.itemMany", ["count": "\($0)"]) } ?? "–")
                                             : row.item.size.map(sizeText) ?? "–")
                    }
                    .width(min: 80, ideal: 100)
                }
                .contextMenu(forSelectionType: String.self) { ids in
                    if !ids.isEmpty {
                        Button(L("mac.download.item")) { download(ids) }
                    }
                } primaryAction: { ids in
                    if let id = ids.first, let item = items.first(where: { $0.id == id }), item.folder {
                        path.append((item.id, item.name))
                    }
                }
            }
        }
        .navigationTitle(path.last?.name ?? L("drive.icloudDrive"))
        .toolbar {
            Button(selected.isEmpty ? L("mac.download.menuDrive") : L("mac.download.menuSelected", ["count": "\(selected.count)"])) {
                download(selected)
            }
            .disabled(selected.isEmpty)
            .help(L("mac.download.helpDrive"))
        }
        .sheet(item: $downloading) { set in
            DownloadSheet(what: .drive, ids: set.ids, title: set.title) { downloading = nil }
        }
        .task(id: "\(path.map(\.id).joined(separator: "/"))|\(library.revision)") { await load() }
    }

    private var rows: [Row] {
        let rows = items.map(Row.init)
        // Mappák elöl, ahogy a Finder is mutatja, azon belül a választott rendezés.
        return rows.filter { $0.item.folder }.sorted(using: order) + rows.filter { !$0.item.folder }.sorted(using: order)
    }

    private func download(_ ids: Set<String>) {
        let chosen = items.filter { ids.contains($0.id) }
        guard !chosen.isEmpty else { return }
        let title = chosen.count == 1 ? chosen[0].name : L("drive.itemMany", ["count": "\(chosen.count)"])
        downloading = DownloadSet(ids: chosen.map(\.id), title: title)
    }

    struct DownloadSet: Identifiable {
        let id = UUID()
        let ids: [String]
        let title: String
    }

    private func open(at depth: Int) {
        path = Array(path.prefix(depth))
    }

    private func load() async {
        loading = true
        defer { loading = false }
        let account = library.account
        let folder = path.last?.id ?? account.driveRoot()
        do {
            items = try await LibraryModel.background { try account.driveChildren(folder: folder, fresh: false) }
            selected = []
            error = nil
        } catch {
            self.error = AppModel.message(error)
        }
    }
}
