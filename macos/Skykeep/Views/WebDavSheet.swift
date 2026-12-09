import SwiftUI

/// Egy WebDAV-szerver (pl. a Synology WebDAV Server, Nextcloud) felvétele tükörnek. A jelszó a
/// Kulcskarikába kerül, a listában csak a cím és a felhasználó marad. A „Kapcsolat tesztelése”
/// egy kis próbafájlt ír, listáz és töröl a célmappában.
struct WebDavSheet: View {
    @Environment(LibraryModel.self) private var library
    @Environment(\.dismiss) private var dismiss
    /// A felvett tükör, a jelszó már a Kulcskarikában.
    let added: (MacMirror) -> Void

    @State private var url = ""
    @State private var user = ""
    @State private var password = ""
    @State private var local = ""
    @State private var limit: UInt32 = 60
    @State private var working = false
    @State private var result: (ok: Bool, text: String)?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(L("mac.davTitle"), systemImage: "server.rack").font(.title2).bold()
            Text(L("mac.davHint")).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)

            Form {
                TextField(L("mac.davUrl"), text: $url, prompt: Text(verbatim: "https://nas.example.com:5006/Share/Skykeep"))
                TextField(L("mac.davUser"), text: $user)
                SecureField(L("mac.davPassword"), text: $password)
                TextField(L("mac.davLocal"), text: $local, prompt: Text(L("mac.davLocalExample")))
                Text(L("mac.davLocalHint")).font(.caption).foregroundStyle(.secondary)
                Picker(L("mac.speedLimit"), selection: $limit) {
                    ForEach(DestinationsView.limits, id: \.self) { mb in
                        Text(mb == 0 ? L("mac.noLimit") : "\(mb) MB/s").tag(mb)
                    }
                }
            }
            .formStyle(.grouped)

            if let result {
                Label(result.text, systemImage: result.ok ? "checkmark.circle" : "exclamationmark.triangle")
                    .foregroundStyle(result.ok ? .green : .red)
                    .fixedSize(horizontal: false, vertical: true)
            }

            HStack {
                Button(L("mac.davTest")) { Task { await test() } }
                if working { ProgressView().controlSize(.small) }
                Spacer()
                Button(L("common.cancel")) { dismiss() }
                Button(L("mac.davAdd")) { Task { await add() } }
                    .buttonStyle(.borderedProminent)
            }
            .disabled(working || url.isEmpty || user.isEmpty || password.isEmpty)
        }
        .padding(20)
        .frame(width: 560)
    }

    private var place: (url: String, user: String, password: String, local: String?) {
        let l = local.trimmingCharacters(in: .whitespaces)
        return (url.trimmingCharacters(in: .whitespaces), user.trimmingCharacters(in: .whitespaces),
                password, l.isEmpty ? nil : l)
    }

    /// A kapcsolat kipróbálása; igaz, ha sikerült.
    @discardableResult
    private func test() async -> Bool {
        let account = library.account
        let p = place
        working = true
        defer { working = false }
        do {
            try await LibraryModel.background {
                try account.macWebdavTest(url: p.url, user: p.user, password: p.password, local: p.local)
            }
            result = (true, L("mac.davOk"))
            return true
        } catch {
            result = (false, AppModel.message(error))
            return false
        }
    }

    /// Előbb kipróbálja; ha jó, a jelszót a Kulcskarikába teszi, és felveszi a tükröt.
    private func add() async {
        guard await test() else { return }
        let account = library.account
        let p = place
        do {
            try await LibraryModel.background {
                try account.macWebdavKeepPassword(url: p.url, user: p.user, password: p.password)
            }
            added(MacMirror(path: p.url, limitMbps: limit, webdavUser: p.user, webdavLocal: p.local, gdriveClientId: nil,
                            enabled: true))
            dismiss()
        } catch {
            result = (false, AppModel.message(error))
        }
    }
}
