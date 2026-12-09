import AppKit
import ServiceManagement
import SwiftUI

/// A Beállítások ablak (⌘,): fiók, nyelv, névjegy.
struct SettingsView: View {
    @Environment(AppModel.self) private var model
    @State private var language = Language.stored
    @State private var languageChanged = false
    @State private var openAtLogin = SMAppService.mainApp.status == .enabled
    @State private var loginNote: String?

    var body: some View {
        Form {
            Section(L("settings.account")) {
                if let appleId = model.appleId, model.screen == .library {
                    LabeledContent(L("settings.yourAppleAccount"), value: appleId)
                    Button(L("settings.signOut")) { Task { await model.signOut() } }
                        .disabled(model.busy)
                } else {
                    Text(L("signin.title")).foregroundStyle(.secondary)
                }
            }

            Section(L("settings.general")) {
                Picker(L("settings.language"), selection: $language) {
                    ForEach(Language.allCases) { Text($0.name).tag($0) }
                }
                .onChange(of: language) { _, new in
                    new.store()
                    languageChanged = new != Language.running
                }
                if languageChanged {
                    HStack {
                        Text(L("mac.languageRestart")).foregroundStyle(.secondary)
                        Spacer()
                        Button(L("mac.restartNow"), action: Self.relaunch)
                    }
                }
            }

            Section {
                Toggle(isOn: $openAtLogin) {
                    Text(L("settings.openAtLogin"))
                    Text(L("settings.openAtLoginDesc"))
                }
                .onChange(of: openAtLogin) { _, on in setOpenAtLogin(on) }
                if let loginNote {
                    Text(loginNote).font(.callout).foregroundStyle(.orange)
                }
            }

            Section(L("mac.about")) {
                LabeledContent("Skykeep", value: Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "–")
                LabeledContent(L("mac.engineVersion", ["version": ""]).trimmingCharacters(in: .whitespaces), value: engineVersion())
                Text(L("settings.licence")).font(.footnote).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .frame(width: 460)
        .fixedSize(horizontal: false, vertical: true)
    }

    /// Bejelentkezési elem be/ki. A macOS a Rendszerbeállításokban jóváhagyást kérhet hozzá.
    private func setOpenAtLogin(_ on: Bool) {
        loginNote = nil
        do {
            if on {
                if !Bundle.main.bundlePath.hasPrefix("/Applications/") {
                    loginNote = L("mac.loginFromApplications")
                }
                try SMAppService.mainApp.register()
            } else {
                try SMAppService.mainApp.unregister()
            }
        } catch {
            loginNote = error.localizedDescription
        }
        if SMAppService.mainApp.status == .requiresApproval {
            loginNote = L("mac.loginApproval")
            SMAppService.openSystemSettingsLoginItems()
        }
        openAtLogin = SMAppService.mainApp.status == .enabled || SMAppService.mainApp.status == .requiresApproval
    }

    /// Új példány indítása, aztán kilépés: a nyelv csak induláskor olvasódik be.
    private static func relaunch() {
        let config = NSWorkspace.OpenConfiguration()
        config.createsNewApplicationInstance = true
        NSWorkspace.shared.openApplication(at: Bundle.main.bundleURL, configuration: config) { _, _ in
            DispatchQueue.main.async { NSApp.terminate(nil) }
        }
    }
}

/// A felület nyelve: a rendszeré, vagy kifejezetten magyar vagy angol. Az app saját
/// `AppleLanguages` beállításában tárolódik, amit a macOS induláskor olvas be.
enum Language: String, CaseIterable, Identifiable {
    case automatic, hu, en

    var id: String { rawValue }

    var name: String {
        switch self {
        case .automatic: L("settings.auto")
        case .hu: "Magyar"
        case .en: "English"
        }
    }

    private static let key = "AppleLanguages"

    /// Ami be van állítva (a következő indulásra).
    static var stored: Language {
        guard let first = UserDefaults.standard.persistentDomain(forName: Bundle.main.bundleIdentifier ?? "")?[key]
            .flatMap({ ($0 as? [String])?.first })
        else { return .automatic }
        return first.hasPrefix("hu") ? .hu : first.hasPrefix("en") ? .en : .automatic
    }

    /// Amivel az app most fut (induláskor rögzül).
    static let running = stored

    func store() {
        switch self {
        case .automatic: UserDefaults.standard.removeObject(forKey: Self.key)
        case .hu, .en: UserDefaults.standard.set([rawValue], forKey: Self.key)
        }
    }
}
