import SwiftUI

/// Az oldalsávban választható helyek: a hat iCloud-szolgáltatás, a mentés és az export.
enum Place: String, CaseIterable, Identifiable {
    case reminders, notes, calendar, contacts, drive, photos
    case backup, destinations, export

    var id: String { rawValue }

    static let services: [Place] = [.reminders, .notes, .calendar, .contacts, .drive, .photos]
    static let keeping: [Place] = [.backup, .destinations, .export]

    var title: String {
        switch self {
        case .reminders: L("sidebar.reminders")
        case .notes: L("sidebar.notes")
        case .calendar: L("sidebar.calendar")
        case .contacts: L("sidebar.contacts")
        case .drive: L("settings.icloudDrive")
        case .photos: L("sidebar.photos")
        case .backup: L("settings.backupTitle")
        case .destinations: L("mac.destTitle")
        case .export: L("settings.exportCopy")
        }
    }

    var symbol: String {
        switch self {
        case .reminders: "checklist"
        case .notes: "note.text"
        case .calendar: "calendar"
        case .contacts: "person.crop.circle"
        case .drive: "icloud"
        case .photos: "photo.on.rectangle"
        case .backup: "externaldrive.badge.icloud"
        case .destinations: "externaldrive.connected.to.line.below"
        case .export: "square.and.arrow.up.on.square"
        }
    }
}

/// A bejelentkezés utáni főablak: oldalsáv és a kiválasztott hely.
struct LibraryView: View {
    @Environment(AppModel.self) private var model
    @SceneStorage("place") private var place: Place?

    var body: some View {
        if let library = model.library {
            NavigationSplitView {
                List(selection: $place) {
                    Section(L("mac.icloud")) {
                        ForEach(Place.services) { row($0, state: library.states[$0]) }
                    }
                    Section(L("mac.backupAndExport")) {
                        ForEach(Place.keeping) { row($0, state: nil) }
                    }
                }
                .navigationSplitViewColumnWidth(min: 200, ideal: 230)
                .safeAreaInset(edge: .bottom) {
                    // Főkapcsoló: az automatikus iCloud-szinkron be/ki (fejlesztés, kézi ellenőrzés).
                    VStack(alignment: .leading, spacing: 2) {
                        Toggle(L("mac.syncSwitch"), isOn: Binding(
                            get: { library.syncEnabled },
                            set: { library.setSync($0) }
                        ))
                        .toggleStyle(.switch)
                        .controlSize(.small)
                        if !library.syncEnabled {
                            Text(L("mac.syncOffHint")).font(.caption2).foregroundStyle(.orange)
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                }
            } detail: {
                detail
            }
            .environment(library)
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        Task { await library.syncAll() }
                    } label: {
                        if library.syncing {
                            ProgressView().controlSize(.small)
                        } else {
                            Label(L("launcher.syncNow"), systemImage: "arrow.clockwise")
                        }
                    }
                    .help(L("launcher.syncNow"))
                    .keyboardShortcut("r", modifiers: .command)
                    .disabled(library.syncing)
                }
            }
        }
    }

    @ViewBuilder
    private var detail: some View {
        switch place {
        case .reminders: RemindersView()
        case .notes: NotesView()
        case .calendar: CalendarView()
        case .contacts: ContactsView()
        case .drive: DriveView()
        case .photos: PhotosView()
        case .backup: BackupView()
        case .destinations: DestinationsView()
        case .export: ExportView()
        case nil: ContentUnavailableView(L("mac.chooseFromSidebar"), systemImage: "sidebar.left")
        }
    }

    private func row(_ place: Place, state: SyncState?) -> some View {
        HStack {
            Label(place.title, systemImage: place.symbol)
            Spacer()
            switch state {
            case .syncing: ProgressView().controlSize(.mini)
            case .paused: Image(systemName: "hourglass").foregroundStyle(.secondary).help(L("ui.advancedDataProtection"))
            case let .failed(why): Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange).help(why)
            case let .done(at): Image(systemName: "checkmark").font(.caption).foregroundStyle(.secondary)
                .help(L("sync.updatedJustNow") + " · " + at.shown(date: .omitted))
            case .idle, nil: EmptyView()
            }
        }
        .tag(place)
    }
}
