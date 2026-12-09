import AVKit
import AppKit
import SwiftUI

/// Fotók mappanézetben: a fotótár gyűjteményei, Év → Hónap mappák és az albumok. Minden képen
/// jelzés mutatja, hogy már a mentésben van-e; a mentett fotó a helyi fájlból nyílik meg
/// (teljes minőség, offline is), a többi az iCloudból.
struct PhotosView: View {
    @Environment(LibraryModel.self) private var library
    @State private var node: Node? = .collection(.library)
    /// A teljes fotótár: azonosítók és készítési idők (az Év/Hónap mappákhoz).
    @State private var all: [(id: String, taken: Date)] = []
    @State private var albums: [PAlbum] = []
    /// Év → hónap → darabszám, betöltéskor egyszer kiszámolva.
    @State private var counts: [Int: [Int: Int]] = [:]
    /// A kiválasztott mappa fotói, hónapok szerint, a legújabb elöl.
    @State private var months: [(month: Date, ids: [String])] = []
    /// Fotó azonosítója → a fájlja a mentési mappán belül.
    @State private var backedUp: [String: String] = [:]
    @State private var opened: String?
    /// Az Információ felugró ablak ennél a fotónál (jobb klikk vagy ⌘I).
    @State private var infoFor: String?
    @State private var tagging: [String]?
    /// Letöltésre kért fotók (a kijelölés, a mappa vagy egy oldalsáv-elem).
    @State private var downloading: DownloadSet?
    /// A rács csoportjai napok (egy hónap megnyitásakor) vagy hónapok szerint.
    @State private var byDay = false
    /// A kijelölt fotók, és az utolsó kattintott (a Shift-kattintás innen jelöl sorozatot).
    @State private var selection: Set<String> = []
    @State private var anchor: String?

    enum Collection: String, CaseIterable { case library, favorites, videos, screenshots }

    enum Node: Hashable {
        case collection(Collection)
        case stats
        case year(Int)
        case month(Int, Int)
        case album(String)
    }

    var body: some View {
        HSplitView {
            sidebar.frame(minWidth: 190, idealWidth: 220, maxWidth: 300)
            Group {
                if node == .stats {
                    PhotoStatsView(backedUp: backedUp) { opened = $0 }
                } else {
                    grid
                }
            }
            .frame(minWidth: 360, maxWidth: .infinity, maxHeight: .infinity)
        }
        .navigationTitle(L("sidebar.photos"))
        .navigationSubtitle(subtitle)
        .sheet(item: Binding(get: { opened.map(Opened.init) }, set: { opened = $0?.id })) { photo in
            Viewer(id: photo.id, backupFile: backupURL(photo.id)) { opened = nil }
        }
        .sheet(item: Binding(get: { tagging.map(TagSet.init) }, set: { tagging = $0?.ids })) { set in
            TagSheet(ids: set.ids) { tagging = nil }
        }
        .sheet(item: $downloading) { set in
            DownloadSheet(what: .photos, ids: set.ids, title: set.title) { downloading = nil }
        }
        .toolbar {
            if node != .stats {
                if !selection.isEmpty {
                    Button(L("mac.deselect")) { selection = [] }
                        .keyboardShortcut(.cancelAction)
                }
                Button(L("mac.info.menu")) {
                    infoFor = selection.count == 1 ? selection.first : nil
                }
                .keyboardShortcut("i", modifiers: .command)
                .disabled(selection.count != 1)
                .help(L("mac.info.help"))
                Button(selection.isEmpty ? L("mac.tag.menu") : L("mac.tag.menuSelected", ["count": "\(selection.count)"])) {
                    tagging = selection.isEmpty ? flat : flat.filter { selection.contains($0) }
                }
                .disabled(months.isEmpty)
                .help(L("mac.selectHint"))
                Button(selection.isEmpty ? L("mac.download.menu") : L("mac.download.menuSelected", ["count": "\(selection.count)"])) {
                    let ids = selection.isEmpty ? flat : flat.filter { selection.contains($0) }
                    downloading = DownloadSet(ids: ids)
                }
                .disabled(months.isEmpty)
                .help(L("mac.download.help"))
            }
        }
        .task(id: library.revision) { await loadLibrary() }
        .task(id: "\(String(describing: node))|\(library.revision)|\(all.count)") { await loadNode() }
    }

    // MARK: - Oldalsáv

    private var sidebar: some View {
        List(selection: $node) {
            Section(L("photos.library")) {
                ForEach(Collection.allCases, id: \.self) { c in
                    Label(title(c), systemImage: symbol(c)).tag(Node.collection(c))
                }
                Label(L("mac.stats.title"), systemImage: "chart.bar").tag(Node.stats)
            }
            Section(L("photos.levels.years")) {
                ForEach(years, id: \.year) { entry in
                    DisclosureGroup {
                        ForEach(entry.months, id: \.self) { m in
                            row(monthName(m), count: count(year: entry.year, month: m), symbol: "folder")
                                .tag(Node.month(entry.year, m))
                                .contextMenu { downloadItem(.month(entry.year, m)) }
                        }
                    } label: {
                        row(String(entry.year), count: count(year: entry.year, month: nil), symbol: "folder")
                            .tag(Node.year(entry.year))
                            .contextMenu { downloadItem(.year(entry.year)) }
                    }
                }
            }
            if !albums.isEmpty {
                Section(L("photos.albums")) {
                    ForEach(albums.filter { $0.parent == nil }, id: \.id) { album in albumRow(album) }
                }
            }
        }
    }

    private func albumRow(_ album: PAlbum) -> AnyView {
        if album.folder {
            AnyView(DisclosureGroup {
                ForEach(albums.filter { $0.parent == album.id }, id: \.id) { child in albumRow(child) }
            } label: {
                Label(album.name, systemImage: "folder")
            })
        } else {
            AnyView(Label(album.name, systemImage: "rectangle.stack").tag(Node.album(album.id))
                .contextMenu { downloadItem(.album(album.id)) })
        }
    }

    private func row(_ text: String, count: Int, symbol: String) -> some View {
        HStack {
            Label(text, systemImage: symbol)
            Spacer()
            Text("\(count)").foregroundStyle(.secondary).monospacedDigit()
        }
    }

    // MARK: - Rács

    private var grid: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16, pinnedViews: [.sectionHeaders]) {
                ForEach(months, id: \.month) { entry in
                    Section {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 110), spacing: 3)], spacing: 3) {
                            ForEach(entry.ids, id: \.self) { id in
                                Thumbnail(id: id, backedUp: backedUp[id] != nil, selected: selection.contains(id))
                                    .onTapGesture(count: 2) { opened = id }
                                    .onTapGesture { select(id) }
                                    .popover(isPresented: Binding(get: { infoFor == id }, set: { if !$0 { infoFor = nil } }),
                                             arrowEdge: .trailing) {
                                        PhotoInfoView(id: id)
                                    }
                                    .contextMenu {
                                        Button(L("mac.info.item")) { infoFor = id }
                                        Button(L("mac.download.item")) {
                                            let ids = selection.contains(id) ? flat.filter { selection.contains($0) } : [id]
                                            downloading = DownloadSet(ids: ids)
                                        }
                                    }
                            }
                        }
                    } header: {
                        HStack {
                            Text(byDay
                                 ? entry.month.formatted(.dateTime.year().month(.wide).day().weekday(.wide).locale(appLocale))
                                 : entry.month.formatted(.dateTime.year().month(.wide).locale(appLocale)))
                                .font(.headline)
                            Text("\(entry.ids.count)").foregroundStyle(.secondary).monospacedDigit()
                            Spacer()
                            let all = entry.ids.allSatisfy { selection.contains($0) }
                            Button(all ? L("mac.deselectGroup") : L("mac.selectGroup")) {
                                if all { selection.subtract(entry.ids) } else { selection.formUnion(entry.ids) }
                            }
                            .buttonStyle(.link)
                        }
                        .padding(.vertical, 6)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(.bar)
                    }
                }
            }
            .padding(.horizontal, 12)
        }
        .overlay {
            if months.isEmpty { ContentUnavailableView(L("mac.noPhotosHere"), systemImage: "photo.on.rectangle") }
        }
    }

    /// A rács fotói a megjelenítés sorrendjében.
    private var flat: [String] { months.flatMap(\.ids) }

    /// Kattintás: csak ez; ⌘: hozzáad/elvesz; Shift: sorozat az előzőleg kattintottól.
    private func select(_ id: String) {
        let flags = NSEvent.modifierFlags
        if flags.contains(.shift), let anchor, let a = flat.firstIndex(of: anchor), let b = flat.firstIndex(of: id) {
            selection.formUnion(flat[min(a, b)...max(a, b)])
        } else if flags.contains(.command) {
            if selection.contains(id) { selection.remove(id) } else { selection.insert(id) }
            anchor = id
        } else {
            selection = selection == [id] ? [] : [id]
            anchor = id
        }
    }

    private var subtitle: String {
        if !selection.isEmpty { return L("photos.selectedItemMany", ["count": "\(selection.count)"]) }
        let ids = months.flatMap(\.ids)
        let done = ids.filter { backedUp[$0] != nil }.count
        return library.backup?.folder?.isEmpty == false
            ? L("mac.backedUpOf", ["done": "\(done)", "total": "\(ids.count)"])
            : L("photos.itemMany", ["count": "\(ids.count)"])
    }

    // MARK: - Adatok

    private var years: [(year: Int, months: [Int])] {
        counts.keys.sorted(by: >).map { ($0, counts[$0]!.keys.sorted(by: >)) }
    }

    private func count(year: Int, month: Int?) -> Int {
        guard let months = counts[year] else { return 0 }
        return month.map { months[$0] ?? 0 } ?? months.values.reduce(0, +)
    }

    private func monthName(_ m: Int) -> String {
        var c = DateComponents()
        c.year = 2000
        c.month = m
        c.day = 1
        let date = Calendar.current.date(from: c) ?? Date()
        return date.formatted(.dateTime.month(.wide).locale(appLocale)).capitalized(with: appLocale)
    }

    private func loadLibrary() async {
        let account = library.account
        if let index = try? await LibraryModel.background({ try account.photoIndex(view: .library) }) {
            all = zip(index.ids, index.taken).map { ($0, Date(unix: $1)) }
            let calendar = Calendar.current
            var map: [Int: [Int: Int]] = [:]
            for p in all {
                let c = calendar.dateComponents([.year, .month], from: p.taken)
                map[c.year ?? 0, default: [:]][c.month ?? 1, default: 0] += 1
            }
            counts = map
        }
        albums = (try? await LibraryModel.background { try account.photoAlbums() }) ?? []
        let files = (try? await LibraryModel.background { try account.macBackedUp() }) ?? []
        backedUp = Dictionary(files.filter { $0.part == "original" }.map { ($0.id, $0.path) }, uniquingKeysWith: { a, _ in a })
        await library.refreshBackup()
    }

    /// „Letöltés…” egy év, hónap vagy album jobb klikkes menüjében: a mappa összes fotója.
    private func downloadItem(_ target: Node) -> some View {
        Button(L("mac.download.item")) {
            Task {
                let ids = await photos(of: target).map(\.id)
                downloading = DownloadSet(ids: ids)
            }
        }
    }

    /// Egy oldalsáv-elem fotói.
    private func photos(of node: Node?) async -> [(id: String, taken: Date)] {
        let account = library.account
        let calendar = Calendar.current
        switch node {
        case .collection(.library), .stats, nil:
            return all
        case let .collection(c):
            let view: PView = switch c {
            case .favorites: .favorites
            case .videos: .videos
            case .screenshots: .screenshots
            case .library: .library
            }
            return await index(account, view)
        case let .year(y):
            return all.filter { calendar.component(.year, from: $0.taken) == y }
        case let .month(y, m):
            return all.filter {
                let c = calendar.dateComponents([.year, .month], from: $0.taken)
                return c.year == y && c.month == m
            }
        case let .album(id):
            return await index(account, .album(id: id))
        }
    }

    private func loadNode() async {
        let calendar = Calendar.current
        let photos = await photos(of: node)
        // Egy hónap napokra bontva, minden más hónapokra.
        let days: Bool = if case .month = node { true } else { false }
        var grouped: [Date: [String]] = [:]
        for p in photos {
            let key = days
                ? calendar.startOfDay(for: p.taken)
                : calendar.date(from: calendar.dateComponents([.year, .month], from: p.taken)) ?? p.taken
            grouped[key, default: []].append(p.id)
        }
        byDay = days
        selection = []
        anchor = nil
        months = grouped.keys.sorted(by: >).map { ($0, grouped[$0]!) }
    }

    private func index(_ account: Account, _ view: PView) async -> [(id: String, taken: Date)] {
        guard let index = try? await LibraryModel.background({ try account.photoIndex(view: view) }) else { return [] }
        return zip(index.ids, index.taken).map { ($0, Date(unix: $1)) }
    }

    private func backupURL(_ id: String) -> URL? {
        guard let folder = library.backup?.folder, !folder.isEmpty, let path = backedUp[id] else { return nil }
        let url = URL(fileURLWithPath: folder).appendingPathComponent(path)
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }

    private func title(_ c: Collection) -> String {
        switch c {
        case .library: L("photos.views.library")
        case .favorites: L("photos.views.favorites")
        case .videos: L("photos.views.videos")
        case .screenshots: L("photos.views.screenshots")
        }
    }

    private func symbol(_ c: Collection) -> String {
        switch c {
        case .library: "photo.on.rectangle"
        case .favorites: "heart"
        case .videos: "video"
        case .screenshots: "camera.viewfinder"
        }
    }

    private struct Opened: Identifiable { let id: String }

    struct DownloadSet: Identifiable {
        let id = UUID()
        let ids: [String]
        var title: String { L("photos.itemMany", ["count": "\(ids.count)"]) }
    }
}

/// Egyszerre legfeljebb néhány kép töltődik az Apple-től, hogy a görgetés ne indítson százat.
private actor Fetches {
    static let shared = Fetches()
    private var running = 0
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func run<T: Sendable>(_ work: @escaping @Sendable () -> T) async -> T {
        if running >= 6 {
            await withCheckedContinuation { waiting.append($0) }
        }
        running += 1
        let result = await Task.detached(priority: .utility) { work() }.value
        running -= 1
        if !waiting.isEmpty { waiting.removeFirst().resume() }
        return result
    }
}

/// Egy fotó képe a gyorsítótárból; ha nincs ott, a motor letölti.
private func picture(_ account: Account, _ id: String, _ size: PSize, _ folder: String) async -> NSImage? {
    let url = LibraryModel.photoCache(folder, id)
    if let image = NSImage(contentsOf: url) { return image }
    let ok = await Fetches.shared.run { (try? account.photoFile(id: id, size: size, path: url.path)) ?? false }
    return ok ? NSImage(contentsOf: url) : nil
}

private struct Thumbnail: View {
    @Environment(LibraryModel.self) private var library
    let id: String
    let backedUp: Bool
    var selected = false
    @State private var image: NSImage?

    var body: some View {
        Rectangle()
            .fill(.quaternary)
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                if let image {
                    Image(nsImage: image).resizable().scaledToFill()
                }
            }
            .clipped()
            .overlay {
                if selected {
                    Rectangle().strokeBorder(Color.accentColor, lineWidth: 4)
                }
            }
            .overlay(alignment: .topLeading) {
                if selected {
                    Image(systemName: "checkmark.circle.fill")
                        .symbolRenderingMode(.palette)
                        .foregroundStyle(.white, Color.accentColor)
                        .font(.title3)
                        .padding(4)
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if backedUp {
                    Image(systemName: "checkmark.circle.fill")
                        .symbolRenderingMode(.palette)
                        .foregroundStyle(.white, .green)
                        .shadow(radius: 1)
                        .padding(4)
                        .help(L("mac.inBackup"))
                }
            }
            .task(id: id) { image = await picture(library.account, id, .thumb, "thumb") }
    }
}

private struct Viewer: View {
    @Environment(LibraryModel.self) private var library
    let id: String
    /// A fotó fájlja a mentésben, ha ott van és a meghajtó elérhető.
    let backupFile: URL?
    let close: () -> Void
    @State private var image: NSImage?
    @State private var item: PItem?
    /// Az Információ oldalsáv látszik-e (az ⓘ gomb).
    @AppStorage("viewer.info") private var showInfo = false

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading) {
                    Text(item?.filename ?? "").bold()
                    HStack(spacing: 6) {
                        if let item { Text(Date(unix: item.takenAt).shown(date: .long)) }
                        Label(backupFile != nil ? L("mac.fromBackup") : L("mac.fromICloud"),
                              systemImage: backupFile != nil ? "externaldrive.fill" : "icloud")
                    }
                    .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                if let backupFile {
                    Button(L("common.showInFolder")) { NSWorkspace.shared.activateFileViewerSelecting([backupFile]) }
                }
                Button {
                    showInfo.toggle()
                } label: {
                    Image(systemName: showInfo ? "info.circle.fill" : "info.circle")
                }
                .help(L("mac.info.help"))
                .keyboardShortcut("i", modifiers: .command)
                Button(L("photos.done"), action: close).keyboardShortcut(.cancelAction)
            }
            .padding()
            HStack(spacing: 0) {
            Group {
                if let backupFile, item?.video == true {
                    MoviePlayer(url: backupFile)
                } else if let image {
                    Image(nsImage: image).resizable().scaledToFit()
                } else {
                    ProgressView()
                }
            }
            .frame(minWidth: 720, minHeight: 520)
                if showInfo {
                    Divider()
                    PhotoInfoView(id: id)
                }
            }
        }
        .task {
            let account = library.account
            item = try? await LibraryModel.background { try account.photoItem(id: id) }
            if let backupFile, item?.video != true, let local = NSImage(contentsOf: backupFile) {
                image = local
            } else {
                image = await picture(account, id, .medium, "medium")
            }
        }
    }
}

/// Videó lejátszása az AppKit lejátszójával (AVPlayerView). A SwiftUI-s `VideoPlayer` ezen a
/// rendszeren már a létrehozásakor összeomlik (_AVKit_SwiftUI típusbetöltés), ezért nem azt
/// használjuk. Bezáráskor a lejátszás leáll.
struct MoviePlayer: NSViewRepresentable {
    let url: URL

    func makeNSView(context: Context) -> AVPlayerView {
        let view = AVPlayerView()
        view.controlsStyle = .floating
        view.player = AVPlayer(url: url)
        return view
    }

    func updateNSView(_ view: AVPlayerView, context: Context) {
        if (view.player?.currentItem?.asset as? AVURLAsset)?.url != url {
            view.player?.pause()
            view.player = AVPlayer(url: url)
        }
    }

    static func dismantleNSView(_ view: AVPlayerView, coordinator: ()) {
        view.player?.pause()
        view.player = nil
    }
}
