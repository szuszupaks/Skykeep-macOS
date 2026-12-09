import SwiftUI

/// Egy tükör takarítása, kérésre: először felmérés (mi van a tükörben, ami a mentésben már
/// nincs – csak a Photos mappában), a listával; a Kukába tétel csak a második kattintásra.
/// A Google Drive-on a Drive Kukájába, mappánál és WebDAV-nál a tükör `.Skykeep-Kuka` mappájába.
struct MirrorCleanSheet: View {
    @Environment(LibraryModel.self) private var library
    @Environment(\.dismiss) private var dismiss
    let place: String
    let isDrive: Bool

    @State private var progress: MacCleanProgress?
    @State private var found: MacMirrorFound?
    @State private var result: MacCleanProgress?
    @State private var error: String?
    @State private var working = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(L("mac.clean.title")).font(.title2).bold()
            Text(place).font(.callout).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            Text(L("mac.clean.hint")).font(.callout).foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            if let p = progress, working {
                ProgressView(value: Double(min(p.done, p.total)), total: Double(max(p.total, 1)))
                Text(p.step == "trashing"
                     ? L("mac.clean.trashing", ["done": "\(p.done)", "total": "\(p.total)",
                                                "bytes": sizeText(Int64(p.bytes))])
                     : L("mac.clean.looking", ["done": "\(p.done)", "total": "\(p.total)"]))
                    .font(.caption).foregroundStyle(.secondary).monospacedDigit()
            } else if working {
                ProgressView().controlSize(.small)
            }

            if let result {
                Label(outcome(result), systemImage: result.problem == nil ? "checkmark.circle" : "exclamationmark.triangle")
                    .foregroundStyle(result.problem == nil ? Color.green : Color.orange)
                    .fixedSize(horizontal: false, vertical: true)
            } else if let found, !working {
                if found.files.isEmpty {
                    Label(L("mac.clean.nothing", ["count": "\(found.onMirror)"]), systemImage: "checkmark.circle")
                        .foregroundStyle(.green)
                } else {
                    Text(L("mac.clean.found", ["count": "\(found.files.count)", "size": sizeText(Int64(found.bytes)),
                                               "total": "\(found.onMirror)"]))
                        .bold()
                    List(found.files, id: \.path) { f in
                        HStack {
                            Text(f.path).lineLimit(1).truncationMode(.middle).textSelection(.enabled)
                            Spacer()
                            Text(sizeText(Int64(f.size))).foregroundStyle(.secondary).monospacedDigit()
                        }
                        .font(.caption)
                    }
                    .frame(minHeight: 220)
                    Text(L(isDrive ? "mac.clean.whereDrive" : "mac.clean.whereFolder"))
                        .font(.caption).foregroundStyle(.secondary)
                }
            }

            if let error {
                Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
            }

            HStack {
                if working {
                    Button(L("common.cancel")) { library.account.macMirrorCleanCancel() }
                }
                Spacer()
                if !working {
                    Button(L(result == nil ? "common.cancel" : "common.close")) { dismiss() }
                        .keyboardShortcut(.cancelAction)
                    if result == nil, let found, !found.files.isEmpty {
                        Button(L("mac.clean.toBin", ["count": "\(found.files.count)"]), role: .destructive) {
                            Task { await trash() }
                        }
                        .keyboardShortcut(.defaultAction)
                    }
                }
            }
        }
        .padding(20)
        .frame(width: 620)
        .task { await look() }
    }

    private func outcome(_ p: MacCleanProgress) -> String {
        if p.cancelled { return L("mac.clean.cancelled", ["done": "\(p.done)"]) }
        if let problem = p.problem { return EngineMessages.localized(problem) }
        var text = L(isDrive ? "mac.clean.doneDrive" : "mac.clean.doneFolder",
                     ["done": "\(p.done)", "size": sizeText(Int64(p.bytes)), "bin": p.bin])
        if p.kept > 0 { text += " " + L("mac.clean.kept", ["count": "\(p.kept)"]) }
        return text
    }

    /// Egy lépés a háttérben, félmásodperces haladással.
    private func run<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async -> T? {
        let account = library.account
        working = true
        error = nil
        let poll = Task {
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(500))
                let p = account.macMirrorCleanProgress()
                if p.running { progress = p }
            }
        }
        defer {
            poll.cancel()
            progress = nil
            working = false
        }
        do {
            return try await LibraryModel.background(work)
        } catch {
            self.error = AppModel.message(error)
            return nil
        }
    }

    private func look() async {
        let account = library.account
        let place = place
        found = await run { try account.macMirrorLook(place: place) }
    }

    private func trash() async {
        let account = library.account
        let place = place
        result = await run { try account.macMirrorClean(place: place) }
    }
}
