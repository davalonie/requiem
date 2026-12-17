import SwiftUI

struct ContentView: View {
    @StateObject private var auth = AuthStore()
    @State private var selectedTab = 0
    @State private var isPlayerPresented = false
    @State private var isPlaying = true

    var body: some View {
        Group {
            if auth.session == nil {
                LoginView(auth: auth)
            } else {
                ZStack(alignment: .bottom) {
                    TabView(selection: $selectedTab) {
                        HomeView()
                            .tag(0)
                            .tabItem {
                                Label("Inicio", systemImage: "house.fill")
                            }

                        SearchView()
                            .tag(1)
                            .tabItem {
                                Label("Buscar", systemImage: "magnifyingglass")
                            }

                        LibraryView()
                            .tag(2)
                            .tabItem {
                                Label("Biblioteca", systemImage: "rectangle.stack.fill")
                            }

                        MoreView(username: auth.session?.username ?? "") {
                            Task {
                                await auth.signOut()
                            }
                        }
                        .tag(3)
                        .tabItem {
                            Label("Más", systemImage: "ellipsis")
                        }
                    }
                    .tint(RequiemTheme.accent)
                    .toolbarBackground(RequiemTheme.background, for: .tabBar)
                    .toolbarBackground(.visible, for: .tabBar)

                    MiniPlayerView(isPlaying: $isPlaying)
                        .padding(.bottom, 58)
                        .onTapGesture {
                            isPlayerPresented = true
                        }
                }
                .fullScreenCover(isPresented: $isPlayerPresented) {
                    PlayerView(isPresented: $isPlayerPresented, isPlaying: $isPlaying)
                }
            }
        }
        .background(RequiemTheme.background)
        .preferredColorScheme(.dark)
    }
}

struct MiniPlayerView: View {
    @Binding var isPlaying: Bool

    var body: some View {
        HStack(spacing: 12) {
            AlbumCover(colors: [.green, .blue, .purple], size: 44)

            VStack(alignment: .leading, spacing: 2) {
                Text("Lisboa")
                    .font(.system(size: 14, weight: .semibold))
                Text("Vera Solano")
                    .font(.system(size: 12))
                    .foregroundStyle(RequiemTheme.muted)
            }

            Spacer()

            Button {
                isPlaying.toggle()
            } label: {
                Image(systemName: isPlaying ? "pause.fill" : "play.fill")
                    .font(.system(size: 22))
                    .foregroundStyle(RequiemTheme.text)
            }
            .buttonStyle(.plain)
        }
        .padding(.horizontal, 12)
        .frame(height: 62)
        .background(Color(hex: "242424"))
        .overlay {
            Rectangle()
                .fill(.white.opacity(0.06))
                .frame(height: 1)
                .frame(maxHeight: .infinity, alignment: .top)
        }
    }
}

struct AlbumCover: View {
    let colors: [Color]
    let size: CGFloat

    var body: some View {
        RoundedRectangle(cornerRadius: size * 0.12, style: .continuous)
            .fill(
                LinearGradient(
                    colors: colors,
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
            )
            .frame(width: size, height: size)
    }
}
