import SwiftUI

/// Emlékeztetők, csak olvasásra: az intelligens listák és a saját listák, mellettük a kiválasztott
/// lista emlékeztetői.
struct RemindersView: View {
    @Environment(LibraryModel.self) private var library
    @State private var lists: [RList] = []
    @State private var counts: RCounts?
    @State private var choice: Choice? = .smart(.today)
    @State private var items: [RItem] = []
    @State private var error: String?

    enum Smart: String, CaseIterable { case today, scheduled, flagged, all, completed }

    enum Choice: Hashable {
        case smart(Smart)
        case list(String)
    }

    var body: some View {
        HSplitView {
            List(selection: $choice) {
                Section(L("reminders.smartList")) {
                    ForEach(Smart.allCases, id: \.self) { smart in
                        HStack {
                            Label(title(smart), systemImage: symbol(smart))
                            Spacer()
                            Text("\(count(smart))").foregroundStyle(.secondary)
                        }
                        .tag(Choice.smart(smart))
                    }
                }
                Section(L("reminders.myLists")) {
                    ForEach(lists, id: \.guid) { list in
                        HStack {
                            Circle().fill(Color(hex: list.colour) ?? .accentColor).frame(width: 10, height: 10)
                            Text(list.title)
                            Spacer()
                            Text("\(list.open)").foregroundStyle(.secondary)
                        }
                        .tag(Choice.list(list.guid))
                    }
                }
            }
            .frame(minWidth: 200, idealWidth: 230, maxWidth: 320)

            Group {
                if let error {
                    ContentUnavailableView(L("common.error"), systemImage: "exclamationmark.triangle", description: Text(error))
                } else if items.isEmpty {
                    ContentUnavailableView(L("reminders.noReminders"), systemImage: "checklist")
                } else {
                    List(items, id: \.guid) { item in ReminderRow(item: item) }
                }
            }
            .frame(minWidth: 320, maxWidth: .infinity, maxHeight: .infinity)
        }
        .navigationTitle(L("reminders.title"))
        .task(id: library.revision) { await loadLists() }
        .task(id: TaskKey(choice: choice, revision: library.revision)) { await loadItems() }
    }

    private struct TaskKey: Equatable { let choice: Choice?; let revision: Int }

    private func title(_ smart: Smart) -> String {
        switch smart {
        case .today: L("reminders.smart.today")
        case .scheduled: L("reminders.smart.scheduled")
        case .flagged: L("reminders.smart.flagged")
        case .all: L("reminders.smart.all")
        case .completed: L("reminders.smart.completed")
        }
    }

    private func symbol(_ smart: Smart) -> String {
        switch smart {
        case .today: "calendar.circle"
        case .scheduled: "calendar"
        case .flagged: "flag"
        case .all: "tray"
        case .completed: "checkmark.circle"
        }
    }

    private func count(_ smart: Smart) -> UInt32 {
        guard let counts else { return 0 }
        switch smart {
        case .today: return counts.today
        case .scheduled: return counts.scheduled
        case .flagged: return counts.flagged
        case .all: return counts.all
        case .completed: return counts.completed
        }
    }

    private func loadLists() async {
        let account = library.account
        lists = (try? await LibraryModel.background { try account.reminderLists() }) ?? []
        counts = try? await LibraryModel.background { try account.reminderCounts() }
    }

    private func loadItems() async {
        let account = library.account
        let view: RView = switch choice {
        case .smart(.today), nil: .today
        case .smart(.scheduled): .scheduled
        case .smart(.flagged): .flagged
        case .smart(.all): .all
        case .smart(.completed): .completed
        case let .list(guid): .list(guid: guid, completed: false)
        }
        do {
            items = try await LibraryModel.background { try account.reminders(view: view) }
            error = nil
        } catch {
            self.error = AppModel.message(error)
        }
    }
}

private struct ReminderRow: View {
    let item: RItem

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: item.completedAt == nil ? "circle" : "checkmark.circle.fill")
                .foregroundStyle(item.completedAt == nil ? Color.secondary : Color.accentColor)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 4) {
                    if let mark = priorityMark { Text(mark).foregroundStyle(.orange).bold() }
                    Text(item.title)
                }
                if let notes = item.notes, !notes.isEmpty {
                    Text(notes).font(.callout).foregroundStyle(.secondary).lineLimit(2)
                }
                if let due = item.dueAt {
                    let date = Date(unix: due)
                    HStack(spacing: 4) {
                        Text(item.allDay ? date.shown(time: .omitted) : date.shown())
                        if item.repeats { Image(systemName: "repeat") }
                    }
                    .font(.caption)
                    .foregroundStyle(date < Date() && item.completedAt == nil ? .red : .secondary)
                }
            }
            Spacer()
            if item.flagged { Image(systemName: "flag.fill").foregroundStyle(.orange) }
        }
        .padding(.leading, item.parentGuid == nil ? 0 : 24)
        .padding(.vertical, 2)
    }

    private var priorityMark: String? {
        switch item.priority {
        case 1: "!!!"
        case 5: "!!"
        case 9: "!"
        default: nil
        }
    }
}

extension Color {
    /// `#rrggbb`-ből.
    init?(hex: String?) {
        guard let hex, hex.hasPrefix("#"), hex.count == 7, let v = UInt32(hex.dropFirst(), radix: 16) else { return nil }
        self.init(red: Double((v >> 16) & 0xFF) / 255, green: Double((v >> 8) & 0xFF) / 255, blue: Double(v & 0xFF) / 255)
    }
}
