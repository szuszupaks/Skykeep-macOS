import SwiftUI

/// A felület szövege a Localizable.xcstrings-ből (macos/scripts/make-strings.py generálja),
/// a Skykeep `{név}` helyőrzőivel. A kulcsok a src/locales/en.json kulcsai.
func L(_ key: String, _ args: [String: String] = [:]) -> String {
    var text = Bundle.main.localizedString(forKey: key, value: key, table: nil)
    for (name, value) in args {
        text = text.replacingOccurrences(of: "{\(name)}", with: value)
    }
    return text
}

/// Szöveg, amelyben **kiemelés** lehet (a fordításokban <strong> volt).
func MarkdownText(_ text: String) -> Text {
    if let attributed = try? AttributedString(markdown: text) {
        return Text(attributed)
    }
    return Text(text)
}

/// Az app nyelvének megfelelő területi beállítás (a dátumok és számok formázásához), nem a
/// rendszeré: a Beállításokban választott nyelvet követi.
let appLocale = Locale(identifier: Bundle.main.preferredLocalizations.first ?? "en")

extension Date {
    /// Unix-másodpercekből.
    init(unix: Int64) { self.init(timeIntervalSince1970: TimeInterval(unix)) }

    func shown(date: Date.FormatStyle.DateStyle = .abbreviated, time: Date.FormatStyle.TimeStyle = .shortened) -> String {
        formatted(Date.FormatStyle(date: date, time: time, locale: appLocale))
    }
}

/// Fájlméret olvasható formában (pl. „2,4 MB”).
func sizeText(_ bytes: Int64) -> String {
    ByteCountFormatStyle(style: .file, locale: appLocale).format(bytes)
}
