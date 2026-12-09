import Foundation
import Observation

/// Egy szolgáltatás szinkronizálásának állapota.
enum SyncState: Equatable {
    case idle
    case syncing
    case done(Date)
    case paused
    case failed(String)
}

/// A bejelentkezett fiók könyvtára: a szinkronizálás és a nézetek közös forrása. A nézetek a
/// könyvtárból olvasnak (a motor `library.db`-jéből), sosem közvetlenül az Apple-től; egy
/// szinkronizálás után a `revision` nő, és a nézetek újraolvasnak.
@MainActor
@Observable
final class LibraryModel {
    let account: Account
    var states: [Place: SyncState] = [:]
    /// Nő, valahányszor egy szolgáltatás szinkronizálása véget ért.
    var revision = 0
    var syncing: Bool { states.values.contains(.syncing) }

    /// A mentés állapota, ahogy a motor jelzi.
    var backup: MacBackupStatus?

    /// Hívódik, ha az Apple lezárta a munkamenetet (kódot vagy új bejelentkezést kér).
    var onSessionLost: (SessionState) -> Void = { _ in }

    /// Az automatikus iCloud-szinkron főkapcsolója (ötperces kör és élő változásjelzés). Kikapcsolva
    /// csak a kézi „Szinkronizálás most” frissít; a mentés és a tükrök kapcsolói ettől függetlenek.
    /// Megmarad újraindítás után.
    var syncEnabled: Bool = UserDefaults.standard.object(forKey: "syncEnabled") as? Bool ?? true

    private var timer: Task<Void, Never>?
    /// Szolgáltatások, amelyekről szinkronizálás közben jött változásjelzés: utána újra.
    private var pending: Set<Place> = []
    /// Az összevárás alatt lévő jelzések (egy szerkesztés több jelzést küld).
    private var settling: Set<Place> = []

    init(account: Account) {
        self.account = account
    }

    /// A könyvtár megnyitásakor: a mentés állapota mindig, a szinkron csak ha be van kapcsolva.
    func start() {
        account.macBackupListen(listener: BackupRelay(self))
        Task { await refreshBackup() }
        if syncEnabled { startSync() }
    }

    /// A főkapcsoló: be- vagy kikapcsolja az automatikus szinkront.
    func setSync(_ on: Bool) {
        syncEnabled = on
        UserDefaults.standard.set(on, forKey: "syncEnabled")
        if on { startSync() } else { stop() }
    }

    /// Első szinkronizálás, aztán ötpercenként újra.
    private func startSync() {
        guard timer == nil else { return }
        // Élő változásjelzés: Jegyzetek, Emlékeztetők, Fotók az Apple push-csatornáján,
        // Naptár és Kontaktok gyors változáskérdéssel. Az ötperces kör alatta marad.
        account.macWatchStart(listener: ChangeRelay(self))
        timer = Task { [weak self] in
            while !Task.isCancelled {
                await self?.syncAll()
                try? await Task.sleep(for: .seconds(300))
            }
        }
    }

    func stop() {
        timer?.cancel()
        timer = nil
        account.macWatchStop()
    }

    /// Az Apple szerint `service` megváltozott: rövid összevárás után csak az szinkronizálódik.
    func changed(_ service: String) {
        guard timer != nil, let place = Place(rawValue: service), Place.services.contains(place) else { return }
        guard settling.insert(place).inserted else { return }
        Task {
            try? await Task.sleep(for: .milliseconds(250))
            settling.remove(place)
            await sync(place)
        }
    }

    /// Mind a hat szolgáltatás egyszerre; mindegyik a saját eredményét jelzi, ahogy végez.
    func syncAll() async {
        guard !syncing else { return }
        let account = account
        let session = await Task.detached(priority: .utility) { account.ensureSession() }.value
        switch session {
        case .code, .signIn, .signedOut:
            onSessionLost(session)
            return
        case .alive, .away:
            break
        }
        await withTaskGroup(of: Void.self) { group in
            for place in Place.services {
                group.addTask { await self.sync(place) }
            }
        }
    }

    private func sync(_ place: Place) async {
        if states[place] == .syncing {
            pending.insert(place)
            return
        }
        states[place] = .syncing
        let account = account
        do {
            let paused: Bool = try await Self.background {
                switch place {
                case .reminders: return try account.remindersSync().paused
                case .notes: return try account.notesSync().paused
                case .photos: return try account.photosSync().paused
                case .contacts: _ = try account.macContactsSync(); return false
                case .calendar: _ = try account.macCalendarSync(); return false
                case .drive: _ = try account.driveChildren(folder: account.driveRoot(), fresh: true); return false
                case .backup, .destinations, .export: return false
                }
            }
            states[place] = paused ? .paused : .done(Date())
            // A Fotók szinkronizálása után a mentés átmásolja, ami új (ha be van kapcsolva).
            if place == .photos && !paused {
                try? await Self.background { try account.macBackupKick() }
            }
        } catch {
            states[place] = .failed(AppModel.message(error))
        }
        revision += 1
        if pending.remove(place) != nil {
            await sync(place)
        }
    }

    func refreshBackup() async {
        let account = account
        backup = try? await Self.background { try account.macBackupStatus() }
    }

    /// Egy blokkoló motorhívás a fő szálon kívül.
    nonisolated static func background<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await Task.detached(priority: .utility) { try work() }.value
    }

    /// A fotók képeinek helye: ~/Library/Caches/Skykeep/photos/<méret>/<id>.
    nonisolated static func photoCache(_ size: String, _ id: String) -> URL {
        let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        let safe = id.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? id
        return caches.appendingPathComponent("Skykeep/photos/\(size)/\(safe)")
    }
}

/// A motor mentési jelzései a fő szálra, a könyvtármodellbe.
final class BackupRelay: BackupListener, @unchecked Sendable {
    private weak var library: LibraryModel?

    @MainActor init(_ library: LibraryModel) { self.library = library }

    func changed(status: MacBackupStatus) {
        Task { @MainActor [weak library] in library?.backup = status }
    }
}

/// A motor változásjelzései a fő szálra, a könyvtármodellbe.
final class ChangeRelay: ChangeListener, @unchecked Sendable {
    private weak var library: LibraryModel?

    @MainActor init(_ library: LibraryModel) { self.library = library }

    func changed(service: String) {
        Task { @MainActor [weak library] in library?.changed(service) }
    }
}
