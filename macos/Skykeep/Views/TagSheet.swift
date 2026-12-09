import SwiftUI

/// Képaláírás és kulcsszó sok fotóra egyszerre (pl. egy nyaralás időszakára). Az iCloudba
/// íródik, ahogy az icloud.com Infó panelje írja: a meglévő képaláírás marad, a kulcsszó a
/// meglévők mellé kerül.
struct TagSheet: View {
    @Environment(LibraryModel.self) private var library
    let ids: [String]
    let close: () -> Void

    @State private var caption = ""
    @State private var keyword = ""
    @State private var running = false
    @State private var done: UInt32 = 0
    @State private var result: MacTagResult?
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(L("mac.tag.title", ["count": "\(ids.count)"])).font(.title3).bold()

            Form {
                TextField(L("mac.tag.caption"), text: $caption, prompt: Text("2026. május – Balaton"))
                TextField(L("mac.tag.keyword"), text: $keyword, prompt: Text("nyaralás"))
            }
            .disabled(running || result != nil)

            Text(L("mac.tag.hint")).font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            if running {
                ProgressView(value: Double(done), total: Double(max(ids.count, 1)))
                Text(L("mac.tag.progress", ["done": "\(done)", "total": "\(ids.count)"]))
                    .font(.caption).foregroundStyle(.secondary).monospacedDigit()
            }

            if let result {
                VStack(alignment: .leading, spacing: 6) {
                    Label(result.cancelled ? L("mac.tag.cancelled")
                          : L("mac.tag.done", ["changed": "\(result.changed)", "unchanged": "\(result.unchanged)"]),
                          systemImage: result.failedCount == 0 ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                        .foregroundStyle(result.failedCount == 0 ? .green : .orange)
                    if result.failedCount > 0 {
                        Text(L("mac.tag.failed", ["count": "\(result.failedCount)"])).font(.callout)
                        ScrollView {
                            Text(result.failed.joined(separator: "\n")).font(.caption).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .frame(maxHeight: 120)
                    }
                }
            }
            if let error { Text(error).foregroundStyle(.red) }

            HStack {
                Spacer()
                if running {
                    Button(L("common.cancel")) { library.account.macTagCancel() }
                } else if result != nil {
                    Button(L("common.done"), action: close).keyboardShortcut(.defaultAction)
                } else {
                    Button(L("common.cancel"), action: close).keyboardShortcut(.cancelAction)
                    Button(L("mac.tag.apply", ["count": "\(ids.count)"]), action: apply)
                        .keyboardShortcut(.defaultAction)
                        .disabled(ids.isEmpty || (caption.trimmingCharacters(in: .whitespaces).isEmpty
                            && keyword.trimmingCharacters(in: .whitespaces).isEmpty))
                }
            }
        }
        .padding(20)
        .frame(width: 480)
    }

    private func apply() {
        let account = library.account
        let ids = ids
        let caption = caption
        let keyword = keyword
        let relay = TagRelay { done = $0 }
        running = true
        error = nil
        Task {
            do {
                result = try await LibraryModel.background {
                    try account.macTagPhotos(ids: ids, caption: caption, keyword: keyword, listener: relay)
                }
            } catch {
                self.error = AppModel.message(error)
            }
            running = false
        }
    }
}

/// A címkézés haladása a motorból a fő szálra.
private final class TagRelay: TagListener, @unchecked Sendable {
    private let tell: @MainActor (UInt32) -> Void

    init(_ tell: @escaping @MainActor (UInt32) -> Void) { self.tell = tell }

    func progress(done: UInt32, total: UInt32) {
        Task { @MainActor in tell(done) }
    }
}
