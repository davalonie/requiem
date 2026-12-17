import SwiftUI

struct SearchView: View {
    @State private var query = ""
    @State private var selectedFilter = "Todo"

    private let filters = ["Todo", "Canciones", "Artistas", "Álbumes", "Playlists"]

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                HStack(spacing: 14) {
                    Image(systemName: "magnifyingglass")
                        .font(.system(size: 21))
                        .foregroundStyle(RequiemTheme.muted)

                    TextField("Canciones, artistas o álbumes", text: $query)
                        .font(.system(size: 16))
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .submitLabel(.search)

                    if !query.isEmpty {
                        Button {
                            query = ""
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .foregroundStyle(RequiemTheme.muted)
                        }
                        .accessibilityLabel("Borrar búsqueda")
                    }
                }
                .padding(.horizontal, 16)
                .frame(height: 56)
                .background(Color(hex: "242424"))
                .clipShape(Capsule())
                .padding(.horizontal, 16)
                .padding(.vertical, 4)

                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        if !query.isEmpty {
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 8) {
                                    ForEach(filters, id: \.self) { filter in
                                        Button {
                                            selectedFilter = filter
                                        } label: {
                                            Text(filter)
                                                .font(.system(size: 14, weight: selectedFilter == filter ? .bold : .medium))
                                                .padding(.horizontal, 16)
                                                .frame(height: 36)
                                                .background(selectedFilter == filter ? RequiemTheme.accent : .white.opacity(0.08))
                                                .foregroundStyle(selectedFilter == filter ? RequiemTheme.background : RequiemTheme.text)
                                                .clipShape(Capsule())
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                            }

                            EmptyState(
                                icon: "magnifyingglass",
                                title: "No hay resultados para «\(query)»",
                                message: "Revisa la ortografía o prueba con otro título o artista."
                            )
                            .padding(.top, 28)
                        } else {
                            EmptyState(
                                icon: "magnifyingglass",
                                title: "Busca en tu biblioteca",
                                message: "Encuentra canciones, artistas, álbumes y playlists."
                            )
                            .padding(.top, 40)
                        }
                    }
                    .padding(.horizontal, 16)
                    .padding(.bottom, 150)
                }
            }
            .background(RequiemTheme.background)
            .toolbar(.hidden, for: .navigationBar)
        }
    }
}

struct LibraryView: View {
    @State private var selectedTab = "Playlists"
    @State private var albumFilter = ""

    private let tabs = ["Playlists", "Álbumes", "Artistas", "Canciones", "Sin conexión"]

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text("Biblioteca")
                        .font(.system(size: 30, weight: .heavy))
                        .padding(.top, 4)

                    HStack(spacing: 8) {
                        CollectionAction(title: "Nueva playlist", icon: "plus")
                        CollectionAction(title: "Importar playlist", icon: "arrow.down")
                    }

                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(tabs, id: \.self) { tab in
                                Button {
                                    selectedTab = tab
                                } label: {
                                    Text(tab)
                                        .font(.system(size: 14, weight: .medium))
                                        .padding(.horizontal, 16)
                                        .frame(height: 34)
                                        .background(selectedTab == tab ? RequiemTheme.accent : .white.opacity(0.08))
                                        .foregroundStyle(selectedTab == tab ? RequiemTheme.background : RequiemTheme.text)
                                        .clipShape(Capsule())
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }

                    tabContent
                        .padding(.top, 8)
                }
                .padding(.horizontal, 16)
                .padding(.top, 16)
                .padding(.bottom, 150)
            }
            .background(RequiemTheme.background)
            .scrollContentBackground(.hidden)
            .toolbar(.hidden, for: .navigationBar)
        }
    }

    @ViewBuilder
    private var tabContent: some View {
        switch selectedTab {
        case "Álbumes":
            VStack(spacing: 12) {
                HStack(spacing: 12) {
                    Image(systemName: "magnifyingglass")
                        .foregroundStyle(RequiemTheme.muted)
                    TextField("Filtrar álbumes", text: $albumFilter)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                }
                .padding(.horizontal, 14)
                .frame(height: 56)
                .background(Color(hex: "242424"))
                .clipShape(Capsule())

                EmptyState(icon: "square.stack", title: "Tus álbumes", message: "Los álbumes de tu biblioteca aparecerán aquí.")
            }
        case "Artistas":
            EmptyState(icon: "person.2", title: "Tus artistas", message: "Los artistas de tu biblioteca aparecerán aquí.")
        case "Canciones":
            EmptyState(icon: "music.note.list", title: "Tus canciones", message: "Las canciones de tu biblioteca aparecerán aquí.")
        case "Sin conexión":
            EmptyState(icon: "arrow.down.circle", title: "Descargas", message: "Tus canciones descargadas aparecerán aquí.")
        default:
            VStack(alignment: .leading, spacing: 12) {
                CollectionItem(icon: "heart.fill", title: "Tus favoritos", subtitle: "Canciones que te gustan")
                EmptyState(icon: "music.note.list", title: "Tus playlists", message: "Tus playlists aparecerán aquí.")
            }
        }
    }
}

struct MoreView: View {
    let username: String
    let onLogout: () -> Void

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .firstTextBaseline) {
                        Text("Más")
                            .font(.system(size: 30, weight: .heavy))
                        Spacer()
                        if !username.isEmpty {
                            Label(username, systemImage: "person.circle")
                                .font(.system(size: 13))
                                .foregroundStyle(RequiemTheme.muted)
                        }
                    }
                    .padding(.bottom, 8)

                    Text("ACTIVIDAD")
                        .font(.system(size: 12, weight: .bold))
                        .tracking(1)
                        .foregroundStyle(RequiemTheme.muted)
                        .padding(.top, 16)
                        .padding(.horizontal, 4)

                    VStack(spacing: 0) {
                        MoreRow(icon: "chart.bar", title: "Estadísticas de escucha", subtitle: "Tu actividad musical")
                        Divider().overlay(.white.opacity(0.06)).padding(.leading, 54)
                        MoreRow(icon: "plus", title: "Elementos pendientes", subtitle: "No hay elementos pendientes")
                    }
                    .background(.white.opacity(0.04))
                    .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))

                    Text("CUENTA Y AJUSTES")
                        .font(.system(size: 12, weight: .bold))
                        .tracking(1)
                        .foregroundStyle(RequiemTheme.muted)
                        .padding(.top, 20)
                        .padding(.horizontal, 4)

                    VStack(spacing: 0) {
                        MoreRow(icon: "gearshape", title: "Ajustes", subtitle: "Preferencias de la aplicación")
                    }
                    .background(.white.opacity(0.04))
                    .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))

                    Button(role: .destructive, action: onLogout) {
                        Label("Cerrar sesión", systemImage: "rectangle.portrait.and.arrow.right")
                            .font(.headline)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(16)
                    }
                    .padding(.top, 18)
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

private struct CollectionAction: View {
    let title: String
    let icon: String

    var body: some View {
        Label(title, systemImage: icon)
            .font(.system(size: 13, weight: .medium))
            .padding(.horizontal, 12)
            .frame(height: 38)
            .overlay {
                RoundedRectangle(cornerRadius: 9)
                    .strokeBorder(.white.opacity(0.2))
            }
            .foregroundStyle(RequiemTheme.muted)
    }
}

private struct CollectionItem: View {
    let icon: String
    let title: String
    let subtitle: String

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: icon)
                .font(.title3)
                .foregroundStyle(RequiemTheme.accent)
                .frame(width: 52, height: 52)
                .background(RequiemTheme.surface)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.system(size: 16, weight: .medium))
                Text(subtitle).font(.system(size: 13)).foregroundStyle(RequiemTheme.muted)
            }
            Spacer()
            Image(systemName: "chevron.right")
                .font(.caption.weight(.semibold))
                .foregroundStyle(RequiemTheme.muted)
        }
        .padding(.vertical, 8)
    }
}

private struct MoreRow: View {
    let icon: String
    let title: String
    let subtitle: String

    var body: some View {
        HStack(spacing: 14) {
            Image(systemName: icon)
                .font(.system(size: 21))
                .foregroundStyle(RequiemTheme.accent)
                .frame(width: 26)
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.system(size: 15, weight: .semibold))
                Text(subtitle).font(.system(size: 12)).foregroundStyle(RequiemTheme.muted)
            }
            Spacer()
            Image(systemName: "chevron.right")
                .font(.caption.weight(.semibold))
                .foregroundStyle(RequiemTheme.muted)
        }
        .padding(.horizontal, 16)
        .frame(minHeight: 64)
    }
}

private struct EmptyState: View {
    let icon: String
    let title: String
    let message: String

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: icon)
                .font(.system(size: 38))
                .foregroundStyle(RequiemTheme.muted.opacity(0.7))
            Text(title)
                .font(.headline)
                .foregroundStyle(RequiemTheme.muted)
                .multilineTextAlignment(.center)
            Text(message)
                .font(.subheadline)
                .foregroundStyle(RequiemTheme.muted)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 20)
        .padding(.vertical, 40)
    }
}
