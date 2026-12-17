import SwiftUI

struct ContentView: View {
    @AppStorage("requiem.ios.serverURL") private var savedServerURL = ""
    @State private var isEditingServer = false
    @State private var reloadID = 0
    @State private var loadError: String?
    @State private var isLoading = false

    var body: some View {
        Group {
            if let serverURL = ServerAddress.origin(from: savedServerURL) {
                NavigationStack {
                    RequiemWebView(
                        serverURL: serverURL,
                        reloadID: reloadID,
                        isLoading: $isLoading,
                        loadError: $loadError
                    )
                        .overlay {
                            if let loadError {
                                ContentUnavailableView {
                                    Label("No se pudo conectar", systemImage: "wifi.exclamationmark")
                                } description: {
                                    Text(loadError)
                                } actions: {
                                    Button("Reintentar") {
                                        self.loadError = nil
                                        reloadID += 1
                                    }
                                    .buttonStyle(.borderedProminent)
                                }
                                .padding()
                                .background(RequiemTheme.background)
                            } else if isLoading {
                                ProgressView()
                                    .tint(RequiemTheme.accent)
                                    .padding(16)
                                    .background(RequiemTheme.surface, in: Capsule())
                            }
                        }
                        .ignoresSafeArea(edges: .bottom)
                        .navigationTitle("Requiem")
                        .navigationBarTitleDisplayMode(.inline)
                        .toolbar {
                            ToolbarItem(placement: .topBarLeading) {
                                Button {
                                    isEditingServer = true
                                } label: {
                                    Image(systemName: "server.rack")
                                }
                                .accessibilityLabel("Cambiar servidor")
                            }

                            ToolbarItem(placement: .topBarTrailing) {
                                Button {
                                    loadError = nil
                                    reloadID += 1
                                } label: {
                                    Image(systemName: "arrow.clockwise")
                                }
                                .accessibilityLabel("Actualizar")
                            }
                        }
                        .sheet(isPresented: $isEditingServer) {
                            ServerAddressView(server: $savedServerURL)
                        }
                }
                .tint(RequiemTheme.accent)
                .preferredColorScheme(.dark)
            } else {
                ServerAddressView(server: $savedServerURL)
            }
        }
        .background(RequiemTheme.background.ignoresSafeArea())
    }
}
