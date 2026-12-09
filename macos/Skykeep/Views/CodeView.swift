import SwiftUI

/// A kétlépcsős azonosítás hatjegyű kódja: eszközre küldve vagy SMS-ben.
struct CodeView: View {
    @Environment(AppModel.self) private var model
    @State private var code = ""
    @FocusState private var focused: Bool

    var body: some View {
        VStack(spacing: 20) {
            if model.codeOptions?.securityKey == true {
                securityKey
            } else {
                entry
            }
        }
        .padding(32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var securityKey: some View {
        VStack(spacing: 16) {
            Image(systemName: "key").font(.system(size: 44, weight: .light)).foregroundStyle(.tint)
            Text(L("codeEntry.securityKeyTitle")).font(.title2).bold()
            Text(L("codeEntry.securityKeyLede")).multilineTextAlignment(.center).foregroundStyle(.secondary)
            Button(L("codeEntry.useDifferentAccount")) { Task { await model.signOut() } }
        }
        .frame(maxWidth: 420)
    }

    private var entry: some View {
        VStack(spacing: 18) {
            Image(systemName: "lock.shield").font(.system(size: 44, weight: .light)).foregroundStyle(.tint)
            Text(L("codeEntry.title")).font(.title2).bold()
            Text(lede).multilineTextAlignment(.center).foregroundStyle(.secondary)

            TextField(L("codeEntry.enterCode"), text: $code)
                .textContentType(.oneTimeCode)
                .font(.system(size: 28, weight: .medium, design: .monospaced))
                .multilineTextAlignment(.center)
                .frame(width: 200)
                .focused($focused)
                .disabled(model.busy)
                .onChange(of: code) { _, new in
                    let digits = String(new.filter(\.isNumber).prefix(6))
                    if digits != new { code = digits }
                    if digits.count == 6 { submit() }
                }

            if model.busy {
                HStack { ProgressView().controlSize(.small); Text(L("codeEntry.checking")) }
            }
            if let notice = model.notice { Text(notice).foregroundStyle(.secondary) }
            if let error = model.error {
                Text(error).foregroundStyle(.red).multilineTextAlignment(.center)
            }
            if (model.codeOptions?.trustedDevices ?? 0) > 0, model.textedPhone == nil {
                MarkdownText(L("codeEntry.allowHelp")).font(.callout).foregroundStyle(.secondary)
            }

            help
            Spacer()
            Text(L("codeEntry.staySignedInAssurance")).font(.footnote).foregroundStyle(.secondary)
        }
        .frame(maxWidth: 440)
        .onAppear { focused = true }
    }

    @ViewBuilder
    private var help: some View {
        if let options = model.codeOptions {
            GroupBox {
                VStack(alignment: .leading, spacing: 8) {
                    if options.tooManyCodesSent {
                        Text(L("codeEntry.tooManyCodes")).foregroundStyle(.orange)
                    } else if options.trustedDevices == 0 && options.phones.isEmpty {
                        Text(L("codeEntry.nowhereHelp"))
                    } else {
                        if options.trustedDevices > 0 {
                            Button(L("codeEntry.sendToDevicesAgain")) { Task { await model.resendToDevices() } }
                        }
                        ForEach(options.phones, id: \.id) { phone in
                            Button(L("codeEntry.textNumber", ["number": phone.maskedNumber])) {
                                code = ""
                                Task { await model.text(phone) }
                            }
                        }
                    }
                }
                .buttonStyle(.link)
                .disabled(model.busy)
                .frame(maxWidth: .infinity, alignment: .leading)
            } label: {
                Text(L("codeEntry.didntGetCode"))
            }
        }
    }

    private var lede: String {
        if let phone = model.textedPhone {
            return L("codeEntry.ledeTexted", ["number": phone.maskedNumber])
        }
        if model.lapsed { return L("codeEntry.ledeLapse") }
        guard let options = model.codeOptions else { return L("codeEntry.ledeDevices") }
        switch options.trustedDevices {
        case 0: return options.phones.isEmpty ? L("codeEntry.ledeNowhere") : L("codeEntry.ledeCanText")
        case 1: return L("codeEntry.ledeOneDevice")
        default: return L("codeEntry.ledeManyDevices", ["devices": String(options.trustedDevices)])
        }
    }

    private func submit() {
        guard !model.busy else { return }
        let value = code
        Task {
            await model.submit(code: value)
            if model.screen == .code { code = "" }
        }
    }
}
