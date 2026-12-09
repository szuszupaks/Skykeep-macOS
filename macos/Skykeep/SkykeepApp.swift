import SwiftUI

@main
struct SkykeepApp: App {
    @State private var model = AppModel()

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .frame(minWidth: 720, minHeight: 560)
                .task { await model.start() }
        }
        .windowResizability(.contentMinSize)

        Settings {
            SettingsView()
                .environment(model)
        }
    }
}

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        switch model.screen {
        case .starting:
            ProgressView(L("common.checkingSession"))
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .signIn:
            SignInView()
        case .code:
            CodeView()
        case .library:
            LibraryView()
        case let .failed(reason):
            ContentUnavailableView(L("common.error"), systemImage: "exclamationmark.triangle", description: Text(reason))
        }
    }
}
