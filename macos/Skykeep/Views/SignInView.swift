import SwiftUI

/// Apple ID és jelszó. A jelszó a gépen marad: a motor SRP-vel bizonyítja, hogy ismered.
struct SignInView: View {
    @Environment(AppModel.self) private var model
    @State private var appleId = ""
    @State private var password = ""
    @FocusState private var focus: Field?

    private enum Field { case appleId, password }

    private var canSubmit: Bool {
        !model.busy && !appleId.trimmingCharacters(in: .whitespaces).isEmpty && !password.isEmpty
    }

    var body: some View {
        VStack(spacing: 20) {
            Image(systemName: "icloud")
                .font(.system(size: 52, weight: .light))
                .foregroundStyle(.tint)
            VStack(spacing: 6) {
                Text(L("signin.title")).font(.title).bold()
                Text(L("signin.lede")).foregroundStyle(.secondary)
            }

            Form {
                TextField(L("signin.appleAccount"), text: $appleId, prompt: Text(L("signin.appleAccountPlaceholder")))
                    .textContentType(.username)
                    .focused($focus, equals: .appleId)
                    .onSubmit { focus = .password }
                SecureField(L("signin.password"), text: $password)
                    .textContentType(.password)
                    .focused($focus, equals: .password)
                    .onSubmit(submit)
            }
            .formStyle(.grouped)
            .frame(maxWidth: 420)
            .disabled(model.busy)

            if let notice = model.notice {
                Text(notice).foregroundStyle(.secondary)
            }
            if let error = model.error {
                Text(error).foregroundStyle(.red).multilineTextAlignment(.center)
            }

            Button(action: submit) {
                if model.busy {
                    ProgressView().controlSize(.small)
                    Text(L("signin.signingIn"))
                } else {
                    Text(L("signin.signIn"))
                }
            }
            .keyboardShortcut(.defaultAction)
            .controlSize(.large)
            .disabled(!canSubmit)

            Spacer()
            VStack(spacing: 4) {
                Label(L("signin.passwordAssurance"), systemImage: "lock")
                Text(L("signin.independence"))
            }
            .font(.footnote)
            .foregroundStyle(.secondary)
        }
        .padding(32)
        .onAppear { focus = .appleId }
    }

    private func submit() {
        guard canSubmit else { return }
        let id = appleId.trimmingCharacters(in: .whitespaces)
        let pw = password
        Task {
            await model.signIn(appleId: id, password: pw)
            password = ""
        }
    }
}
