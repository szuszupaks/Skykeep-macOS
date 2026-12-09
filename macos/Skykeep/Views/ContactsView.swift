import SwiftUI

/// Kontaktok, csak olvasásra: a lista keresővel, mellette a kiválasztott kártya.
struct ContactsView: View {
    @Environment(LibraryModel.self) private var library
    @State private var contacts: [MacContact] = []
    @State private var selected: String?
    @State private var search = ""

    var body: some View {
        HSplitView {
            List(contacts, id: \.guid, selection: $selected) { contact in
                Text(Self.name(contact)).lineLimit(1)
            }
            .searchable(text: $search, placement: .sidebar, prompt: L("contacts.searchAria"))
            .frame(minWidth: 220, idealWidth: 260, maxWidth: 360)

            Group {
                if let contact = contacts.first(where: { $0.guid == selected }) {
                    ContactCard(contact: contact)
                } else {
                    ContentUnavailableView(L("ui.selectAContact"), systemImage: "person.crop.circle",
                                           description: Text(L("contacts.countMany", ["count": "\(contacts.count)"])))
                }
            }
            .frame(minWidth: 320, maxWidth: .infinity, maxHeight: .infinity)
        }
        .navigationTitle(L("contacts.title"))
        .task(id: "\(search)|\(library.revision)") {
            let account = library.account
            let query = search.trimmingCharacters(in: .whitespaces)
            contacts = (try? await LibraryModel.background {
                try account.macContacts(search: query.isEmpty ? nil : query)
            }) ?? []
        }
    }

    static func name(_ c: MacContact) -> String {
        if c.isCompany, let company = c.company, !company.isEmpty { return company }
        let name = [c.firstName, c.lastName].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " ")
        return name.isEmpty ? (c.company ?? L("contacts.dupes.noName")) : name
    }
}

private struct ContactCard: View {
    let contact: MacContact

    var body: some View {
        Form {
            Section {
                HStack(spacing: 14) {
                    Image(systemName: contact.isCompany ? "building.2.crop.circle.fill" : "person.crop.circle.fill")
                        .font(.system(size: 48)).foregroundStyle(.secondary)
                    VStack(alignment: .leading) {
                        Text(ContactsView.name(contact)).font(.title2).bold()
                        if !contact.isCompany, let company = contact.company, !company.isEmpty {
                            Text(company).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            if !contact.methods.isEmpty {
                Section {
                    ForEach(Array(contact.methods.enumerated()), id: \.offset) { _, method in
                        LabeledContent(label(method)) {
                            Text(method.value).textSelection(.enabled).multilineTextAlignment(.trailing)
                        }
                    }
                }
            }
            if let birthday = contact.birthday, !birthday.isEmpty {
                Section { LabeledContent(L("contacts.birthday"), value: birthday) }
            }
            if let notes = contact.notes, !notes.isEmpty {
                Section(L("contacts.notes")) { Text(notes).textSelection(.enabled) }
            }
        }
        .formStyle(.grouped)
    }

    /// Az Apple címkéje (pl. `_$!<Mobile>!$_` → mobil) vagy a fajta neve.
    private func label(_ m: Method) -> String {
        if let raw = m.label, !raw.isEmpty {
            let clean = raw.replacingOccurrences(of: "_$!<", with: "").replacingOccurrences(of: ">!$_", with: "")
            switch clean.lowercased() {
            case "mobile": return L("contacts.label.mobile")
            case "home": return L("contacts.label.home")
            case "work": return L("contacts.label.work")
            case "main": return L("contacts.label.main")
            case "other": return L("contacts.label.other")
            case "iphone": return "iPhone"
            default: return clean
            }
        }
        switch m.kind {
        case "phone": return L("contacts.kind.phone")
        case "email": return L("contacts.kind.email")
        case "url": return L("contacts.kind.url")
        case "address": return L("contacts.address")
        default: return m.kind
        }
    }
}
