import SwiftUI

/// Naptár, csak olvasásra: a szinkronizált időszak (előző hónaptól három hónapra előre)
/// eseményei napokra bontva, a naptár színével.
struct CalendarView: View {
    @Environment(LibraryModel.self) private var library
    @State private var days: [(day: Date, events: [MacEvent])] = []
    @State private var colours: [String: Color] = [:]
    @State private var titles: [String: String] = [:]

    var body: some View {
        Group {
            if days.isEmpty {
                ContentUnavailableView(L("ui.nothingOnThisDay"), systemImage: "calendar")
            } else {
                ScrollViewReader { proxy in
                    List {
                        ForEach(days, id: \.day) { entry in
                            Section(entry.day.formatted(Date.FormatStyle(date: .complete, time: .omitted, locale: appLocale))) {
                                ForEach(entry.events, id: \.guid) { event in
                                    EventRow(event: event, colour: colours[event.calendarGuid], calendar: titles[event.calendarGuid])
                                }
                            }
                            .id(entry.day)
                        }
                    }
                    .onAppear {
                        let today = Calendar.current.startOfDay(for: Date())
                        if let first = days.first(where: { $0.day >= today }) { proxy.scrollTo(first.day, anchor: .top) }
                    }
                }
            }
        }
        .navigationTitle(L("sidebar.calendar"))
        .task(id: library.revision) { await load() }
    }

    private func load() async {
        let account = library.account
        let now = Date()
        let from = Int64(Calendar.current.date(byAdding: .month, value: -1, to: now)!.timeIntervalSince1970)
        let to = Int64(Calendar.current.date(byAdding: .month, value: 4, to: now)!.timeIntervalSince1970)
        let calendars = (try? await LibraryModel.background { try account.macCalendars() }) ?? []
        colours = Dictionary(calendars.map { ($0.guid, Color(hex: $0.colour) ?? .accentColor) }, uniquingKeysWith: { a, _ in a })
        titles = Dictionary(calendars.map { ($0.guid, $0.title) }, uniquingKeysWith: { a, _ in a })
        let events = (try? await LibraryModel.background { try account.macEvents(from: from, to: to) }) ?? []
        let grouped = Dictionary(grouping: events) { Calendar.current.startOfDay(for: Date(unix: $0.startsAt)) }
        days = grouped.keys.sorted().map { day in
            (day, grouped[day]!.sorted { ($0.allDay ? 0 : 1, $0.startsAt) < ($1.allDay ? 0 : 1, $1.startsAt) })
        }
    }
}

private struct EventRow: View {
    let event: MacEvent
    let colour: Color?
    let calendar: String?

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            RoundedRectangle(cornerRadius: 2).fill(colour ?? .accentColor).frame(width: 4)
            VStack(alignment: .leading, spacing: 2) {
                Text(event.title).bold()
                Text(time).font(.caption).foregroundStyle(.secondary)
                if let location = event.location, !location.isEmpty {
                    Label(location, systemImage: "mappin").font(.caption).foregroundStyle(.secondary)
                }
            }
            Spacer()
            if let calendar { Text(calendar).font(.caption).foregroundStyle(.secondary) }
        }
        .padding(.vertical, 2)
    }

    private var time: String {
        if event.allDay { return L("calendar.allDay") }
        let style = Date.FormatStyle(date: .omitted, time: .shortened, locale: appLocale)
        return "\(Date(unix: event.startsAt).formatted(style)) – \(Date(unix: event.endsAt).formatted(style))"
    }
}
