import Foundation
import Observation

/// Hol tart az app: indul, bejelentkezést vagy kódot vár, vagy bent van.
enum Screen: Equatable {
    case starting
    case signIn
    case code
    case library
    case failed(String)
}

/// Az egyetlen Apple-fiók és a bejelentkezés állapota. Minden motorhívás blokkoló (a Rust
/// a saját tokio-futtatóján várja ki a hálózatot), ezért háttérszálon fut, sosem a fő szálon.
@MainActor
@Observable
final class AppModel {
    var screen: Screen = .starting
    var busy = false
    var error: String?
    var notice: String?
    var codeOptions: CodeOptions?
    /// A telefonszám, amelyre SMS-t kértünk; ilyenkor a kódot ehhez kell beküldeni.
    var textedPhone: TrustedPhone?
    /// Az Apple a mentett munkamenet folytatásához kér kódot (nem friss bejelentkezés).
    var lapsed = false
    var appleId: String?
    /// A bejelentkezett fiók könyvtára és szinkronizálása; csak a könyvtár képernyőn van.
    private(set) var library: LibraryModel?

    private var account: Account?

    // MARK: - Indulás

    func start() async {
        do {
            let dir = try Self.stateDirectory()
            let account = try await background { try Account(stateDir: dir.path) }
            self.account = account
            guard account.hasSession() else {
                screen = .signIn
                return
            }
            appleId = account.appleId()
            enterLibrary()
            // A könyvtár azonnal látszik; az Apple-lel a háttérben egyeztetünk.
            switch try await background({ try account.reopen() }) {
            case .library:
                break
            case .code:
                leaveLibrary()
                lapsed = true
                await loadCodeOptions()
            case .signIn:
                leaveLibrary()
                notice = L("account.appleSignedOut")
                screen = .signIn
            }
        } catch {
            if account == nil {
                screen = .failed(Self.message(error))
            }
            // Hálózati hiba a reopen közben: a mentett munkamenettel bent maradunk.
        }
    }

    // MARK: - Bejelentkezés

    func signIn(appleId: String, password: String) async {
        guard let account else { return }
        await perform {
            let result = try await self.background { try account.signIn(appleId: appleId, password: password) }
            self.appleId = account.appleId() ?? appleId
            switch result {
            case .complete:
                self.enterLibrary()
            case .needsCode:
                self.lapsed = false
                await self.loadCodeOptions()
            }
        }
    }

    func submit(code: String) async {
        guard let account else { return }
        let phone = textedPhone
        await perform {
            if let phone {
                try await self.background { try account.submitSmsCode(phoneId: phone.id, code: code) }
            } else {
                try await self.background { try account.submitCode(code: code) }
            }
            self.appleId = account.appleId() ?? self.appleId
            self.textedPhone = nil
            self.enterLibrary()
        }
    }

    func resendToDevices() async {
        guard let account else { return }
        await perform {
            try await self.background { try account.resendToDevices() }
            self.textedPhone = nil
            self.notice = L("codeEntry.sentAgainNotice")
        }
    }

    func text(_ phone: TrustedPhone) async {
        guard let account else { return }
        await perform {
            try await self.background { try account.sendSms(phoneId: phone.id) }
            self.textedPhone = phone
        }
    }

    func signOut() async {
        guard let account else { return }
        await perform {
            try await self.background { try account.signOut() }
            self.leaveLibrary()
            self.appleId = nil
            self.codeOptions = nil
            self.textedPhone = nil
            self.screen = .signIn
        }
    }

    // MARK: - Könyvtár

    private func enterLibrary() {
        guard let account else { return }
        screen = .library
        if library == nil {
            let library = LibraryModel(account: account)
            library.onSessionLost = { [weak self] state in
                Task { await self?.sessionLost(state) }
            }
            self.library = library
            library.start()
        }
    }

    private func leaveLibrary() {
        library?.stop()
        library = nil
    }

    /// Az Apple szinkronizálás közben lezárta a munkamenetet.
    private func sessionLost(_ state: SessionState) async {
        leaveLibrary()
        if state == .code {
            lapsed = true
            await loadCodeOptions()
        } else {
            notice = L("account.appleSignedOut")
            screen = .signIn
        }
    }

    // MARK: - Segédek

    private func loadCodeOptions() async {
        guard let account else { return }
        do {
            codeOptions = try await background { try account.codeOptions() }
        } catch {
            codeOptions = nil
            self.error = Self.message(error)
        }
        screen = .code
    }

    /// Egy felhasználói művelet: foglaltság jelzése, a hiba megjelenítése.
    private func perform(_ work: @escaping () async throws -> Void) async {
        busy = true
        error = nil
        notice = nil
        defer { busy = false }
        do {
            try await work()
        } catch {
            self.error = Self.message(error)
        }
    }

    nonisolated private func background<T>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await Task.detached(priority: .userInitiated) { try work() }.value
    }

    /// ~/Library/Application Support/Skykeep: a munkamenet és a fiók könyvtára.
    nonisolated static func stateDirectory() throws -> URL {
        let base = try FileManager.default.url(
            for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true)
        let dir = base.appendingPathComponent("Skykeep", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    nonisolated static func message(_ error: Error) -> String {
        if let engine = error as? EngineError, case let .Failed(reason) = engine {
            return EngineMessages.localized(reason)
        }
        return error.localizedDescription
    }
}
