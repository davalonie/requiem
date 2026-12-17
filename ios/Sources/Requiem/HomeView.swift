import SwiftUI

struct HomeView: View {
    private let albums = [
        HomeAlbum(title: "Postales", subtitle: "Vera Solano", colors: [.green, .blue, .purple]),
        HomeAlbum(title: "Mareas", subtitle: "Lúa Norte, Faro Sur", colors: [.mint, .teal]),
        HomeAlbum(title: "Cádiz", subtitle: "Vera Solano", colors: [.indigo, .purple])
    ]

    private let shelfColumns = [
        GridItem(.flexible(), spacing: 8),
        GridItem(.flexible(), spacing: 8)
    ]

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    Text("Buenos días")
                        .font(.system(size: 24, weight: .heavy))
                        .tracking(-0.2)
                        .padding(.bottom, -6)

                    LazyVGrid(columns: shelfColumns, spacing: 8) {
                        FavoriteShortcut()
                    }

                    VStack(alignment: .leading, spacing: 10) {
                        Text("Hecho para ti")
                            .font(.system(size: 22, weight: .bold))

                        Text("Escucha música durante unos días y aparecerán recomendaciones.")
                            .font(.subheadline)
                            .foregroundStyle(RequiemTheme.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    VStack(alignment: .leading, spacing: 12) {
                        Text("Añadido recientemente")
                            .font(.system(size: 22, weight: .bold))

                        ScrollView(.horizontal, showsIndicators: false) {
                            LazyHStack(alignment: .top, spacing: 14) {
                                ForEach(albums) { album in
                                    HomeAlbumCard(album: album)
                                }
                            }
                        }
                        .padding(.horizontal, -16)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.top, 20)
                .padding(.bottom, 150)
            }
            .background(RequiemTheme.background)
            .scrollContentBackground(.hidden)
            .toolbar(.hidden, for: .navigationBar)
        }
    }
}

private struct HomeAlbum: Identifiable {
    let title: String
    let subtitle: String
    let colors: [Color]
    var id: String { title }
}

private struct FavoriteShortcut: View {
    var body: some View {
        HStack(spacing: 10) {
            ZStack {
                LinearGradient(
                    colors: [Color(hex: "6D3FD0"), RequiemTheme.accent],
                    startPoint: .topLeading,
                    endPoint: .bottomTrailing
                )
                Image(systemName: "heart.fill")
                    .font(.title3)
                    .foregroundStyle(.white)
            }
            .frame(width: 56, height: 56)

            Text("Tus favoritos")
                .font(.system(size: 13, weight: .bold))
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)

            Image(systemName: "play.fill")
                .font(.system(size: 13, weight: .bold))
                .foregroundStyle(RequiemTheme.background)
                .frame(width: 32, height: 32)
                .background(RequiemTheme.accent)
                .clipShape(Circle())
                .padding(.trailing, 8)
                .accessibilityHidden(true)
        }
        .frame(height: 56)
        .background(.white.opacity(0.08))
        .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
        .accessibilityElement(children: .combine)
    }
}

private struct HomeAlbumCard: View {
    let album: HomeAlbum

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            AlbumCover(colors: album.colors, size: 148)
                .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))

            Text(album.title)
                .font(.system(size: 14, weight: .bold))
                .lineLimit(1)
                .padding(.top, 10)

            Text(album.subtitle)
                .font(.system(size: 12))
                .foregroundStyle(RequiemTheme.muted)
                .lineLimit(2)
                .padding(.top, 3)
        }
        .frame(width: 148, alignment: .leading)
    }
}
