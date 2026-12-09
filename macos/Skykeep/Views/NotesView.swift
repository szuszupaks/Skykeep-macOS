import SwiftUI

/// Jegyzetek, csak olvasásra: mappák, a mappa jegyzetei, és a kiválasztott jegyzet szövege a
/// formázásával.
struct NotesView: View {
    @Environment(LibraryModel.self) private var library
    @State private var folders: [NFolder] = []
    @State private var folder: String? = Self.all
    @State private var notes: [NItem] = []
    @State private var selected: String?
    @State private var doc: NDoc?
    @State private var search = ""

    /// Az „Összes iCloud” saját azonosítója a listában.
    private static let all = "\u{0}all"

    var body: some View {
        HSplitView {
            List(selection: $folder) {
                Label(L("notes.allICloud"), systemImage: "folder").tag(Self.all)
                ForEach(folders, id: \.guid) { f in
                    HStack {
                        Label(f.title, systemImage: f.trash ? "trash" : "folder")
                        Spacer()
                        Text("\(f.count)").foregroundStyle(.secondary)
                    }
                    .tag(f.guid)
                }
            }
            .frame(minWidth: 170, idealWidth: 200, maxWidth: 280)

            List(notes, id: \.guid, selection: $selected) { note in
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 4) {
                        if note.pinned { Image(systemName: "pin.fill").font(.caption).foregroundStyle(.orange) }
                        if note.locked { Image(systemName: "lock.fill").font(.caption) }
                        Text(note.title).bold().lineLimit(1)
                    }
                    HStack(spacing: 6) {
                        if let at = note.modifiedAt { Text(Date(unix: at).shown(date: .numeric, time: .omitted)) }
                        Text(note.snippet ?? L("notes.noAdditionalText")).lineLimit(1)
                    }
                    .font(.caption)
                    .foregroundStyle(.secondary)
                }
                .padding(.vertical, 2)
            }
            .searchable(text: $search, placement: .sidebar, prompt: L("notes.searchNotes"))
            .frame(minWidth: 220, idealWidth: 280, maxWidth: 400)

            Group {
                if let doc {
                    NoteText(doc: doc)
                } else {
                    ContentUnavailableView(L("notes.selectNote"), systemImage: "note.text")
                }
            }
            .frame(minWidth: 320, maxWidth: .infinity, maxHeight: .infinity)
        }
        .navigationTitle(L("sidebar.notes"))
        .task(id: library.revision) {
            let account = library.account
            folders = (try? await LibraryModel.background { try account.noteFolders() }) ?? []
        }
        .task(id: "\(folder ?? "")|\(search)|\(library.revision)") { await loadNotes() }
        .task(id: "\(selected ?? "")|\(library.revision)") { await loadDoc() }
    }

    private func loadNotes() async {
        let account = library.account
        let query = search.trimmingCharacters(in: .whitespaces)
        let folderGuid = folder == Self.all ? nil : folder
        notes = (try? await LibraryModel.background {
            query.isEmpty ? try account.notes(folderGuid: folderGuid) : try account.searchNotes(query: query)
        }) ?? []
    }

    private func loadDoc() async {
        guard let selected else { doc = nil; return }
        let account = library.account
        doc = try? await LibraryModel.background { try account.note(guid: selected) }
    }
}

/// Egy jegyzet szövege a Jegyzetek formázásával: cím, fejléc, félkövér, dőlt, aláhúzott,
/// áthúzott, fix szélességű, hivatkozás, ellenőrzőlista-jelek.
private struct NoteText: View {
    let doc: NDoc

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                if let at = doc.modifiedAt {
                    Text(Date(unix: at).shown(date: .long))
                        .font(.caption).foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity)
                }
                if doc.locked {
                    Label(L("notes.lockedReadOnly"), systemImage: "lock").foregroundStyle(.secondary)
                }
                Text(Self.attributed(doc))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(24)
        }
    }

    /// A motor UTF-16 egységekben adja a szakaszokat; ezekből lesz az AttributedString.
    static func attributed(_ doc: NDoc) -> AttributedString {
        let text = doc.text.replacingOccurrences(of: "\u{FFFC}", with: "▢")
        let ns = text as NSString
        let result = NSMutableAttributedString(string: text, attributes: [.font: NSFont.systemFont(ofSize: 14)])
        for span in doc.spans {
            let range = NSRange(location: Int(span.start), length: Int(span.length))
            guard range.location + range.length <= ns.length else { continue }
            var font: NSFont = switch span.style {
            case 0: .systemFont(ofSize: 24, weight: .bold)
            case 1: .systemFont(ofSize: 18, weight: .bold)
            case 2: .systemFont(ofSize: 15, weight: .semibold)
            case 4: .monospacedSystemFont(ofSize: 13, weight: .regular)
            default: .systemFont(ofSize: 14)
            }
            var traits: NSFontDescriptor.SymbolicTraits = []
            if span.bold { traits.insert(.bold) }
            if span.italic { traits.insert(.italic) }
            if !traits.isEmpty {
                let descriptor = font.fontDescriptor.withSymbolicTraits(font.fontDescriptor.symbolicTraits.union(traits))
                font = NSFont(descriptor: descriptor, size: font.pointSize) ?? font
            }
            result.addAttribute(.font, value: font, range: range)
            if span.underline { result.addAttribute(.underlineStyle, value: NSUnderlineStyle.single.rawValue, range: range) }
            if span.strike { result.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: range) }
            if let link = span.link, let url = URL(string: link) { result.addAttribute(.link, value: url, range: range) }
            if span.quote { result.addAttribute(.foregroundColor, value: NSColor.secondaryLabelColor, range: range) }
        }
        // Ellenőrzőlista-jelek a sorok elé, hátulról előre, hogy a korábbi tartományok ne csússzanak.
        let checks = doc.spans.filter { $0.checked != nil }.sorted { $0.start > $1.start }
        var seenLines = Set<Int>()
        for span in checks where Int(span.start) <= ns.length {
            let line = ns.lineRange(for: NSRange(location: Int(span.start), length: 0)).location
            guard seenLines.insert(line).inserted else { continue }
            result.insert(NSAttributedString(string: span.checked == true ? "☑ " : "☐ "), at: line)
        }
        return (try? AttributedString(result, including: \.appKit)) ?? AttributedString(text)
    }
}
