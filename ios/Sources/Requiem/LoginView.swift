import SwiftUI

struct LoginView: View {
    @ObservedObject var auth: AuthStore
    @State private var server = "https://requiem.home.netsistemas.com"
    @State private var username = ""
    @State private var password = ""

    var body: some View {
        GeometryReader { geometry in
            ScrollView {
                VStack(spacing: 0) {
                    HStack(spacing: 12) {
                        Image(systemName: "music.note")
                            .font(.system(size: 20, weight: .semibold))
                            .foregroundStyle(.white)
                            .frame(width: 40, height: 40)
                            .background(
                                LinearGradient(
                                    colors: [Color(hex: "6D3FD0"), RequiemTheme.accent],
                                    startPoint: .topLeading,
                                    endPoint: .bottomTrailing
                                )
                            )
                            .clipShape(RoundedRectangle(cornerRadius: 11, style: .continuous))

                        Text("Requiem")
                            .font(.system(size: 30, weight: .bold, design: .rounded))
                    }
                    .padding(.bottom, 28)

                    VStack(alignment: .leading, spacing: 16) {
                        Text("Iniciar sesión")
                            .font(.title2.weight(.semibold))
                            .padding(.bottom, 2)

                        if let error = auth.errorMessage {
                            Text(error)
                                .font(.footnote)
                                .foregroundStyle(Color.red.opacity(0.9))
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(12)
                                .background(Color.red.opacity(0.1))
                                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                                .accessibilityAddTraits(.updatesFrequently)
                        }

                        LoginField(title: "Servidor") {
                            TextField("https://", text: $server)
                                .keyboardType(.URL)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .textContentType(.URL)
                                .accessibilityLabel("Dirección del servidor")
                        }

                        LoginField(title: "Usuario") {
                            TextField("Usuario", text: $username)
                                .textInputAutocapitalization(.never)
                                .autocorrectionDisabled()
                                .textContentType(.username)
                                .accessibilityLabel("Usuario")
                        }

                        LoginField(title: "Contraseña") {
                            SecureField("Contraseña", text: $password)
                                .textContentType(.password)
                                .submitLabel(.go)
                                .onSubmit { submit() }
                                .accessibilityLabel("Contraseña")
                        }

                        Button(action: submit) {
                            HStack(spacing: 10) {
                                if auth.isSigningIn {
                                    ProgressView()
                                        .tint(RequiemTheme.background)
                                }
                                Text(auth.isSigningIn ? "Conectando…" : "Iniciar sesión")
                                    .font(.headline)
                            }
                            .foregroundStyle(RequiemTheme.background)
                            .frame(maxWidth: .infinity)
                            .frame(height: 48)
                            .background(RequiemTheme.accent)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        }
                        .disabled(auth.isSigningIn || username.isEmpty || password.isEmpty)
                        .opacity(username.isEmpty || password.isEmpty ? 0.7 : 1)
                        .padding(.top, 4)
                    }
                    .padding(24)
                    .frame(maxWidth: 384, alignment: .leading)
                    .background(RequiemTheme.surface)
                    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 16, style: .continuous)
                            .strokeBorder(.white.opacity(0.05))
                    }
                    .shadow(color: .black.opacity(0.35), radius: 24, y: 12)

                    Text("Usa tu cuenta de Requiem para continuar.")
                        .font(.footnote)
                        .foregroundStyle(RequiemTheme.muted)
                        .multilineTextAlignment(.center)
                        .padding(.top, 20)
                }
                .frame(minHeight: geometry.size.height)
                .frame(maxWidth: .infinity)
                .padding(16)
            }
            .background(RequiemTheme.background.ignoresSafeArea())
        }
        .foregroundStyle(RequiemTheme.text)
        .preferredColorScheme(.dark)
    }

    private func submit() {
        Task {
            await auth.signIn(server: server, username: username, password: password)
        }
    }
}

private struct LoginField<Field: View>: View {
    let title: String
    let field: Field

    init(title: String, @ViewBuilder field: () -> Field) {
        self.title = title
        self.field = field()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(RequiemTheme.muted)
            field
                .font(.system(size: 15))
                .padding(.horizontal, 16)
                .frame(height: 48)
                .background(RequiemTheme.background)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(.white.opacity(0.1))
                }
        }
    }
}
