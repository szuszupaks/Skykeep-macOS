import Charts
import SwiftUI

/// Statisztika és szűrés a fotótárról: darabszám és méret típus, év és formátum szerint, mi
/// van már a mentésben; szűrés dátumra, típusra, méretre, mentési állapotra és fotótárra, a
/// találatok rendezhető táblázatban (dupla kattintás: megnyitás).
struct PhotoStatsView: View {
    @Environment(LibraryModel.self) private var library
    /// Fotó azonosítója → mentve van-e (a Fotók nézet adja).
    let backedUp: [String: String]
    let open: (String) -> Void

    @State private var facts: [MacPhotoFacts] = []
    @State private var filter = Filter()
    @State private var showSize = false
    @State private var order = [KeyPathComparator(\Row.size, order: .reverse)]
    @State private var selection: Set<String> = []
    @State private var tagging: [String]?

    struct Filter: Equatable {
        var byDate = false
        var from = Calendar.current.date(byAdding: .year, value: -1, to: Date()) ?? Date()
        var to = Date()
        var kind = "all"
        var minMB = ""
        var maxMB = ""
        var backup = "all"
        var library = "all"
    }

    struct Row: Identifiable {
        let facts: MacPhotoFacts
        let saved: Bool
        var id: String { facts.id }
        var name: String { facts.filename ?? "" }
        var taken: Int64 { facts.takenAt }
        var size: Int64 { facts.size }
        var kind: String { facts.kind }
        var pixels: Int64 { facts.width * facts.height }
        var savedOrder: Int { saved ? 1 : 0 }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                summary(all, title: L("mac.stats.total"))
                charts
                filterForm
                results
            }
            .padding(20)
        }
        .sheet(item: Binding(get: { tagging.map(TagSet.init) }, set: { tagging = $0?.ids })) { set in
            TagSheet(ids: set.ids) { tagging = nil }
        }
        .task(id: library.revision) {
            let account = library.account
            facts = (try? await LibraryModel.background { try account.macPhotoFacts() }) ?? []
        }
    }

    // MARK: - Összesítés

    private var all: [Row] { facts.map { Row(facts: $0, saved: backedUp[$0.id] != nil) } }

    private func summary(_ rows: [Row], title: String) -> some View {
        let total = rows.reduce(Int64(0)) { $0 + $1.size }
        let saved = rows.filter(\.saved)
        let largest = rows.max { $0.size < $1.size }
        return GroupBox {
            Grid(alignment: .leading, horizontalSpacing: 24, verticalSpacing: 8) {
                GridRow {
                    Text("").gridColumnAlignment(.leading)
                    Text(L("mac.stats.count")).foregroundStyle(.secondary).gridColumnAlignment(.trailing)
                    Text(L("mac.stats.size")).foregroundStyle(.secondary).gridColumnAlignment(.trailing)
                }
                line(L("mac.stats.total"), rows)
                line(L("mac.stats.photos"), rows.filter { $0.kind == "image" })
                line(L("mac.stats.live"), rows.filter { $0.kind == "live" })
                line(L("mac.stats.videos"), rows.filter { $0.kind == "video" })
                Divider().gridCellUnsizedAxes(.horizontal)
                line(L("mac.stats.inBackup"), saved)
                line(L("mac.stats.notInBackup"), rows.filter { !$0.saved })
                Divider().gridCellUnsizedAxes(.horizontal)
                GridRow {
                    Text(L("mac.stats.average"))
                    Text("")
                    Text(rows.isEmpty ? "–" : sizeText(total / Int64(rows.count))).monospacedDigit()
                }
                if let largest {
                    GridRow {
                        Text(L("mac.stats.largest"))
                        Text(largest.name.isEmpty ? L("mac.stats.noName") : largest.name).lineLimit(1)
                        Text(sizeText(largest.size)).monospacedDigit()
                    }
                }
            }
            .padding(6)
        } label: {
            Text(title).font(.headline)
        }
    }

    private func line(_ label: String, _ rows: [Row]) -> some View {
        GridRow {
            Text(label)
            Text("\(rows.count)").monospacedDigit()
            Text(sizeText(rows.reduce(Int64(0)) { $0 + $1.size })).monospacedDigit()
        }
    }

    // MARK: - Grafikonok

    private var charts: some View {
        HStack(alignment: .top, spacing: 16) {
            GroupBox {
                Chart(byYear, id: \.year) { entry in
                    BarMark(x: .value(L("photos.levels.years"), String(entry.year)),
                            y: .value(showSize ? L("mac.stats.size") : L("mac.stats.count"),
                                      showSize ? Double(entry.size) / 1_073_741_824 : Double(entry.count)))
                }
                .chartYAxisLabel(showSize ? "GB" : L("mac.stats.count"))
                .frame(height: 200)
            } label: {
                HStack {
                    Text(L("mac.stats.byYear")).font(.headline)
                    Spacer()
                    Picker(L("mac.stats.showBy"), selection: $showSize) {
                        Text(L("mac.stats.count")).tag(false)
                        Text(L("mac.stats.size")).tag(true)
                    }
                    .pickerStyle(.segmented)
                    .fixedSize()
                }
            }
            GroupBox {
                Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 6) {
                    ForEach(byFormat, id: \.format) { entry in
                        GridRow {
                            Text(entry.format).bold()
                            Text("\(entry.count)").monospacedDigit().gridColumnAlignment(.trailing)
                            Text(sizeText(entry.size)).monospacedDigit().gridColumnAlignment(.trailing)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(6)
            } label: {
                Text(L("mac.stats.byFormat")).font(.headline)
            }
            .frame(width: 260)
        }
    }

    private var byYear: [(year: Int, count: Int, size: Int64)] {
        let calendar = Calendar.current
        var map: [Int: (Int, Int64)] = [:]
        for f in facts {
            let y = calendar.component(.year, from: Date(unix: f.takenAt))
            map[y, default: (0, 0)].0 += 1
            map[y, default: (0, 0)].1 += f.size
        }
        return map.keys.sorted().map { ($0, map[$0]!.0, map[$0]!.1) }
    }

    private var byFormat: [(format: String, count: Int, size: Int64)] {
        var map: [String: (Int, Int64)] = [:]
        for f in facts {
            let ext = (f.filename as NSString?)?.pathExtension.uppercased() ?? ""
            let format = ext.isEmpty ? "–" : ext
            map[format, default: (0, 0)].0 += 1
            map[format, default: (0, 0)].1 += f.size
        }
        return map.keys.sorted { map[$0]!.1 > map[$1]!.1 }.map { ($0, map[$0]!.0, map[$0]!.1) }
    }

    // MARK: - Szűrés

    private var filterForm: some View {
        GroupBox {
            Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 10) {
                GridRow {
                    Toggle(L("mac.stats.dateRange"), isOn: $filter.byDate)
                    HStack {
                        DatePicker("", selection: $filter.from, displayedComponents: .date).labelsHidden()
                        Text("–")
                        DatePicker("", selection: $filter.to, displayedComponents: .date).labelsHidden()
                    }
                    .disabled(!filter.byDate)
                }
                GridRow {
                    Text(L("mac.stats.kind"))
                    Picker("", selection: $filter.kind) {
                        Text(L("mac.stats.all")).tag("all")
                        Text(L("mac.stats.photos")).tag("image")
                        Text(L("mac.stats.live")).tag("live")
                        Text(L("mac.stats.videos")).tag("video")
                    }
                    .labelsHidden().pickerStyle(.segmented).fixedSize()
                }
                GridRow {
                    Text(L("mac.stats.size"))
                    HStack {
                        TextField(L("mac.stats.minSize"), text: $filter.minMB).frame(width: 110)
                        Text("–")
                        TextField(L("mac.stats.maxSize"), text: $filter.maxMB).frame(width: 110)
                        Text("MB").foregroundStyle(.secondary)
                    }
                }
                GridRow {
                    Text(L("mac.stats.backup"))
                    Picker("", selection: $filter.backup) {
                        Text(L("mac.stats.all")).tag("all")
                        Text(L("mac.stats.inBackup")).tag("saved")
                        Text(L("mac.stats.notInBackup")).tag("missing")
                    }
                    .labelsHidden().pickerStyle(.segmented).fixedSize()
                }
                GridRow {
                    Text(L("mac.stats.library"))
                    Picker("", selection: $filter.library) {
                        Text(L("photos.bothLibraries")).tag("all")
                        Text(L("photos.personalLibrary")).tag("personal")
                        Text(L("photos.sharedLibrary")).tag("shared")
                    }
                    .labelsHidden().pickerStyle(.segmented).fixedSize()
                }
            }
            .padding(6)
            HStack {
                Spacer()
                Button(L("mac.stats.reset")) { filter = Filter() }.disabled(filter == Filter())
            }
        } label: {
            Text(L("mac.stats.filter")).font(.headline)
        }
    }

    private var filtered: [Row] {
        let f = filter
        let minBytes = Double(f.minMB.replacingOccurrences(of: ",", with: ".")).map { Int64($0 * 1_048_576) }
        let maxBytes = Double(f.maxMB.replacingOccurrences(of: ",", with: ".")).map { Int64($0 * 1_048_576) }
        let from = Int64(Calendar.current.startOfDay(for: f.from).timeIntervalSince1970)
        let to = Int64(Calendar.current.startOfDay(for: f.to).timeIntervalSince1970) + 86_400
        return all.filter { r in
            (!f.byDate || (r.taken >= from && r.taken < to))
                && (f.kind == "all" || r.kind == f.kind)
                && (minBytes == nil || r.size >= minBytes!)
                && (maxBytes == nil || r.size <= maxBytes!)
                && (f.backup == "all" || (f.backup == "saved") == r.saved)
                && (f.library == "all" || (f.library == "shared") == r.facts.sharedLibrary)
        }
    }

    // MARK: - Találatok

    private var results: some View {
        let rows = filtered.sorted(using: order)
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(L("mac.stats.results", ["count": "\(rows.count)", "size": sizeText(rows.reduce(Int64(0)) { $0 + $1.size })]))
                    .font(.headline)
                Spacer()
                Button(L("mac.tag.forResults")) { tagging = rows.map(\.id) }
                    .disabled(rows.isEmpty)
            }
            Table(rows, selection: $selection, sortOrder: $order) {
                TableColumn(L("mac.stats.name"), value: \.name) { r in
                    Text(r.name.isEmpty ? L("mac.stats.noName") : r.name)
                }
                TableColumn(L("mac.stats.date"), value: \.taken) { r in
                    Text(Date(unix: r.taken).shown())
                }
                .width(min: 120, ideal: 150)
                TableColumn(L("mac.stats.size"), value: \.size) { r in
                    Text(sizeText(r.size)).monospacedDigit()
                }
                .width(min: 70, ideal: 90)
                TableColumn(L("mac.stats.kind"), value: \.kind) { r in
                    Text(kindName(r.kind))
                }
                .width(min: 60, ideal: 80)
                TableColumn(L("mac.stats.resolution"), value: \.pixels) { r in
                    Text("\(r.facts.width) × \(r.facts.height)").monospacedDigit()
                }
                .width(min: 90, ideal: 110)
                TableColumn(L("mac.stats.saved"), value: \.savedOrder) { r in
                    Image(systemName: r.saved ? "checkmark.circle.fill" : "circle")
                        .foregroundStyle(r.saved ? .green : .secondary)
                }
                .width(50)
            }
            .contextMenu(forSelectionType: String.self) { _ in } primaryAction: { ids in
                if let id = ids.first { open(id) }
            }
            .frame(minHeight: 360)
        }
    }

    private func kindName(_ kind: String) -> String {
        switch kind {
        case "video": L("photos.video")
        case "live": "Live"
        default: L("photos.photo")
        }
    }
}

/// Egy fotócsoport a címkéző ablakhoz.
struct TagSet: Identifiable {
    let ids: [String]
    var id: Int { ids.hashValue }
}
