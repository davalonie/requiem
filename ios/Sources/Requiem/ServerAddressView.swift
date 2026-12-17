import SwiftUI

struct ServerAddressView: View {
    @Binding var server: String
    @Environment(\.dismiss) private var dismiss
    @State private var address = ""
    @State private var errorMessage: String?

    var body: some View {
        NavigationStack {
            VStack(spacing: 20) {
                Image(systemName: "music.note")
                    .font(.system(size: 34, weight: .semibold))
                    .foregroundStyle(RequiemTheme.accent)
                    .frame(width: 76, height: 76)
                    .background(RequiemTheme.surface)
                    .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))

                VStack(spacing: 8) {
                    Text("Conectar con Requiem")
                        .font(.title2.weight(.bold))
                    Text("Introduce la dirección HTTPS de tu servidor. La interfaz se carga desde la web de Requiem y se mantiene al día con ella.")
                        .font(.subheadline)
                        .foregroundStyle(RequiemTheme.muted)
                        .multilineTextAlignment(.center)
                }

                VStack(alignment: .leading, spacing: 8) {
                    Text("Servidor")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(RequiemTheme.muted)

                    TextField("https://musica.ejemplo.es", text: $address)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .textContentType(.URL)
                        .submitLabel(.go)
                        .onSubmit(connect)
                        .padding(14)
                        .background(RequiemTheme.surface)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .accessibilityLabel("Dirección del servidor")
                }

                if let errorMessage {
                    Text(errorMessage)
                        .font(.footnote)
                        .foregroundStyle(.red)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityAddTraits(.updatesFrequently)
                }

                Button(action: connect) {
                    Text("Conectar")
                        .font(.headline)
                        .foregroundStyle(RequiemTheme.background)
                        .frame(maxWidth: .infinity)
                        .frame(height: 50)
                        .background(RequiemTheme.accent)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .disabled(address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)

                Spacer(minLength: 0)
            }
            .padding(24)
            .frame(maxWidth: 440)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(RequiemTheme.background.ignoresSafeArea())
            .foregroundStyle(RequiemTheme.text)
            .navigationTitle("Servidor")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if !server.isEmpty {
                    ToolbarItem(placement: .topBarLeading) {
                        Button("Cancelar") {
                            dismiss()
                        }
                    }
                }
            }
            .onAppear {
                address = server
            }
        }
        .preferredColorScheme(.dark)
    }

    private func connect() {
        guard let origin = ServerAddress.origin(from: address) else {
            errorMessage = "Introduce un origen HTTPS válido, sin ruta ni parámetros."
            return
        }

        server = origin.absoluteString
        dismiss()
    }
}

enum ServerAddress {
    static func origin(from value: String) -> URL? {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard
            let components = URLComponents(string: trimmed),
            components.scheme?.lowercased() == "https",
            let host = components.host,
            !host.isEmpty,
            components.port.map({ (1...65535).contains($0) }) ?? true,
            components.user == nil,
            components.password == nil,
            components.query == nil,
            components.fragment == nil,
            components.path.isEmpty || components.path == "/",
            let url = components.url
        else {
            return nil
        }

        return url
    }
}
