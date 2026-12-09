import AppKit
import SwiftUI

/// Google Drive tükörnek: a saját Google Cloud-kliensed (Desktop app) azonosítójával és
/// titkával bejelentkezés a böngészőben. Az app csak a saját „Skykeep” mappáját látja a
/// Drive-on (drive.file). A titok és a tartós hozzáférés a Kulcskarikába kerül.
struct GDriveSheet: View {
    @Environment(LibraryModel.self) private var library
    @Environment(\.dismiss) private var dismiss
    let added: (MacMirror) -> Void

    @State private var clientId = ""
    @State private var clientSecret = ""
    @State private var limit: UInt32 = 0
    @State private var working = false
    @State private var result: (ok: Bool, text: String)?
    @State private var importing = false

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(L("mac.gdTitle"), systemImage: "icloud.and.arrow.up").font(.title2).bold()
            Text(L("mac.gdHint")).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)

            GroupBox {
                VStack(alignment: .leading, spacing: 4) {
                    Text(L("mac.gdSteps")).font(.callout).fixedSize(horizontal: false, vertical: true)
                    Link(L("mac.gdConsole"), destination: URL(string: "https://console.cloud.google.com/apis/credentials")!)
                        .font(.callout)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }

            HStack {
                Button(L("mac.gdLoadJson")) { importing = true }
                Text(L("mac.gdLoadJsonHint")).font(.caption).foregroundStyle(.secondary)
            }

            Form {
                TextField(L("mac.gdClientId"), text: $clientId,
                          prompt: Text(verbatim: "1234567890-abc.apps.googleusercontent.com"))
                SecureField(L("mac.gdClientSecret"), text: $clientSecret)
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
                if working {
                    ProgressView().controlSize(.small)
                    Text(L("mac.gdWaiting")).font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button(L("common.cancel")) { dismiss() }
                Button(L("mac.gdSignIn")) { Task { await signIn() } }
                    .buttonStyle(.borderedProminent)
                    .disabled(working || clientId.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .padding(20)
        .frame(width: 600)
        .fileImporter(isPresented: $importing, allowedContentTypes: [.json]) { picked in
            if case let .success(url) = picked { load(url) }
        }
    }

    /// A Google Cloud Console-ból letöltött kliensfájl (`client_secret_….json`): a Desktop app
    /// kliensnél `installed`, máshol `web` alatt van az azonosító és a titok. A fájl csak itt,
    /// a gépen kerül beolvasásra; a titok a bejelentkezés után a Kulcskarikába kerül.
    private func load(_ url: URL) {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard let data = try? Data(contentsOf: url),
              let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let client = (json["installed"] ?? json["web"]) as? [String: Any],
              let id = client["client_id"] as? String
        else {
            result = (false, L("mac.gdJsonBad"))
            return
        }
        clientId = id
        clientSecret = client["client_secret"] as? String ?? ""
        result = json["installed"] == nil ? (false, L("mac.gdJsonNotDesktop")) : (true, L("mac.gdJsonOk"))
    }

    /// Bejelentkezés: a motor egy helyi címet nyit, a böngésző megnyitja a Google oldalát, a
    /// motor megvárja a választ (legfeljebb öt percig), és a hozzáférést a Kulcskarikába teszi.
    private func signIn() async {
        let account = library.account
        let id = clientId.trimmingCharacters(in: .whitespaces)
        let secret = clientSecret.trimmingCharacters(in: .whitespaces)
        working = true
        result = nil
        defer { working = false }
        do {
            let url = try await LibraryModel.background { try account.macGdriveBegin(clientId: id) }
            if let u = URL(string: url) { NSWorkspace.shared.open(u) }
            try await LibraryModel.background { try account.macGdriveFinish(clientId: id, clientSecret: secret) }
            result = (true, L("mac.gdOk"))
            added(MacMirror(path: "Google Drive › Skykeep", limitMbps: limit, webdavUser: nil,
                            webdavLocal: nil, gdriveClientId: id, enabled: true))
            dismiss()
        } catch {
            result = (false, AppModel.message(error))
        }
    }
}
