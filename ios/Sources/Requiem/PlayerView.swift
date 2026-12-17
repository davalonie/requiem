import SwiftUI

struct PlayerView: View {
    @Binding var isPresented: Bool
    @Binding var isPlaying: Bool
    @State private var progress: Double = 0.58
    @State private var isShuffleEnabled = false
    @State private var isRepeating = false

    var body: some View {
        GeometryReader { geometry in
            let coverSize = min(
                max(geometry.size.width - 48, 0),
                min(geometry.size.height * 0.5, 430)
            )

            ZStack {
                RequiemTheme.background.ignoresSafeArea()

                RadialGradient(
                    colors: [
                        Color(red: 0.28, green: 0.16, blue: 0.48).opacity(0.72),
                        RequiemTheme.background
                    ],
                    center: .top,
                    startRadius: 20,
                    endRadius: 500
                )
                .ignoresSafeArea()

                VStack(spacing: 0) {
                    HStack {
                        Button {
                            isPresented = false
                        } label: {
                            Image(systemName: "chevron.down")
                                .font(.title3.weight(.semibold))
                                .frame(width: 44, height: 44)
                        }

                        Spacer()

                        VStack(spacing: 2) {
                            Text("AUTOPLAY")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(RequiemTheme.muted)
                            Text("Música similar")
                                .font(.headline)
                        }

                        Spacer()

                        Button {} label: {
                            Image(systemName: "ellipsis")
                                .font(.title3)
                                .frame(width: 44, height: 44)
                        }
                    }
                    .padding(.horizontal, 10)
                    .padding(.top, 8)

                    Spacer(minLength: 12)

                    AlbumCover(
                        colors: [.green, .blue, .purple],
                        size: coverSize
                    )
                    .shadow(color: .black.opacity(0.42), radius: 24, y: 14)

                    Spacer(minLength: 26)

                    HStack(alignment: .center, spacing: 16) {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Cádiz")
                                .font(.title.weight(.bold))
                            Text("Vera Solano")
                                .font(.title3)
                                .foregroundStyle(RequiemTheme.muted)
                        }

                        Spacer()

                        Button {} label: {
                            Image(systemName: "plus.circle")
                                .font(.title)
                        }
                    }
                    .padding(.horizontal, 26)

                    VStack(spacing: 6) {
                        Slider(value: $progress)
                            .tint(.white)

                        HStack {
                            Text("0:14")
                            Spacer()
                            Text("0:24")
                        }
                        .font(.caption)
                        .foregroundStyle(RequiemTheme.muted)
                    }
                    .padding(.horizontal, 26)
                    .padding(.top, 24)

                    HStack {
                        Button {
                            isShuffleEnabled.toggle()
                        } label: {
                            Image(systemName: "shuffle")
                                .foregroundStyle(isShuffleEnabled ? RequiemTheme.accent : RequiemTheme.text)
                        }

                        Spacer()

                        Button {} label: {
                            Image(systemName: "backward.fill")
                        }

                        Spacer()

                        Button {
                            isPlaying.toggle()
                        } label: {
                            Image(systemName: isPlaying ? "pause.fill" : "play.fill")
                                .font(.title)
                                .foregroundStyle(.black)
                                .frame(width: 72, height: 72)
                                .background(RequiemTheme.accent)
                                .clipShape(Circle())
                        }

                        Spacer()

                        Button {} label: {
                            Image(systemName: "forward.fill")
                        }

                        Spacer()

                        Button {
                            isRepeating.toggle()
                        } label: {
                            Image(systemName: "repeat")
                                .foregroundStyle(isRepeating ? RequiemTheme.accent : RequiemTheme.text)
                        }
                    }
                    .font(.title2)
                    .padding(.horizontal, 32)
                    .padding(.top, 16)
                    .padding(.bottom, 10)

                    Button {} label: {
                        Label("Cola", systemImage: "list.bullet")
                            .font(.headline)
                            .foregroundStyle(RequiemTheme.text)
                    }
                    .padding(.bottom, 24)
                }
            }
        }
        .foregroundStyle(RequiemTheme.text)
    }
}
