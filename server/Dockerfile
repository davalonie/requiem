# Requiem 1.0 in one image (#91): the Rust server with its converter, the web with Requiem Core, and Python only for
# the helper that yt-dlp and ytmusicapi need. Built from the repository root:
#   docker build -f server/Dockerfile -t requiem:local .

# Stage 1: the server, the converter and Requiem Core for the browser (#68), with the toolchain of
# rust-toolchain.toml and the wasm-bindgen that Cargo.lock pins.
FROM rust:1.100.1-slim-trixie@sha256:bdf548b9314415469f081d13981d641e7720fb716ca288af2006993cdf8fd819 AS rust
WORKDIR /src
# Compiler jobs: lower it on a small machine (docker build --build-arg CARGO_BUILD_JOBS=2).
ARG CARGO_BUILD_JOBS=4
ENV CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS
COPY rust-toolchain.toml Cargo.toml Cargo.lock ./
RUN rustup target add wasm32-unknown-unknown \
    && cargo install wasm-bindgen-cli --locked --version "$(awk '/^name = "wasm-bindgen"$/{getline; gsub(/[^0-9.]/,""); print; exit}' Cargo.lock)"
COPY crates/ ./crates/
COPY server/ ./server/
# The build folder stays out of the layer: only what the next stages take is kept.
RUN cargo build -p requiem-wasm --target wasm32-unknown-unknown --release --locked \
    && wasm-bindgen --target web --out-dir /out/pkg target/wasm32-unknown-unknown/release/requiem_wasm.wasm \
    && cargo build -p requiem-server --bins --release --locked \
    && install -Ds -t /out/bin target/release/requiem-server target/release/requiem-convert \
    && rm -rf target

# Stage 2: the web (Vite + Svelte + Tailwind).
FROM node:24-alpine@sha256:a34ab6d7f6f4813f4d0c5469d74685604b962fbdbf5793a7bc7b4998ecb867c8 AS web
WORKDIR /assets
ARG MUSIC_APP_NAME=Requiem
ENV VITE_APP_NAME=$MUSIC_APP_NAME
# Exactly what the lockfile pins (the versions Dependabot audits).
COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci --ignore-scripts --no-fund --no-audit
COPY frontend/ ./frontend/
COPY --from=rust /out/pkg ./frontend/src/lib/playback/pkg
RUN cd frontend && REQUIEM_CORE_PREBUILT=1 npm run build

# Stage 3: what runs. Debian (glibc) because of Deno, which yt-dlp needs to solve YouTube's player challenge.
FROM python:3.12-slim@sha256:5e2bdb1b0d542d5039cffb8181c65930093949194a65c365dfb1b0fe13a4fa5b
# Explicit Debian security fix; keep the chosen version reviewable.
RUN apt-get update \
    && apt-get install -y --no-install-recommends zlib1g=1:1.3.dfsg+really1.3.1-1+deb13u1 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=denoland/deno:bin@sha256:b507583d3c68ba69f3ed2ce5969ae5b8b70f43421c781279c7aea06435263543 /deno /usr/local/bin/deno
# Static FFmpeg avoids the desktop dependency tree of the Debian package. It still needs vulnerability scanning.
COPY --from=mwader/static-ffmpeg:9.0.2@sha256:7d9bdaaf887f7e6ce6151f67325c344074b5ff1fb75316011c3376503e449a7b /ffmpeg /ffprobe /usr/local/bin/
COPY --from=mwader/static-ffmpeg:9.0.2@sha256:7d9bdaaf887f7e6ce6151f67325c344074b5ff1fb75316011c3376503e449a7b /versions.json /usr/local/share/ffmpeg-components.json
WORKDIR /app
COPY server/helper/requirements.lock ./helper/
RUN groupadd -g 1000 app \
    && useradd -u 1000 -g app -M -d /nonexistent -s /usr/sbin/nologin app \
    && pip install --no-cache-dir --disable-pip-version-check --no-deps -r helper/requirements.lock \
    && python -m compileall -q "$(python -c 'import sysconfig; print(sysconfig.get_path("purelib"))')" \
    && python -m pip uninstall --yes pip \
    && install -d -o app -g app /app/data /app/cache /music
COPY server/helper/requiem_helper.py ./helper/
COPY --from=web /assets/frontend/dist/ ./web/
COPY --from=rust /out/bin/ /usr/local/bin/

# glibc gives each thread its own memory arena, and what a large answer frees in one is not used by the others. Two are
# enough here: an import of 1,800 songs peaks at about half the memory (docs/multiplatform/server.md, «Speed»).
ENV MALLOC_ARENA_MAX=2 \
    REQUIEM_LISTEN=0.0.0.0:8000 \
    REQUIEM_DATA_DIR=/app/data \
    REQUIEM_WEB_DIR=/app/web \
    MUSIC_DIR=/music \
    MUSIC_CACHE_DIR=/app/cache \
    REQUIEM_HELPER_PYTHON=/usr/local/bin/python3 \
    REQUIEM_HELPER_SCRIPT=/app/helper/requiem_helper.py \
    PYTHONDONTWRITEBYTECODE=1

ARG REQUIEM_COMMIT
ARG REQUIEM_VERSION=dev
LABEL org.opencontainers.image.revision=$REQUIEM_COMMIT \
      org.opencontainers.image.version=$REQUIEM_VERSION \
      org.opencontainers.image.source=https://github.com/davalonie/requiem \
      org.opencontainers.image.title=Requiem \
      org.opencontainers.image.description="Self-hosted music server and web app on top of Navidrome" \
      org.opencontainers.image.licenses=GPL-3.0-only

EXPOSE 8000
USER 1000:1000
# Answered by the server itself: it never starts the Python helper.
HEALTHCHECK --interval=20s --timeout=5s --start-period=30s --retries=5 CMD ["requiem-server", "health"]
ENTRYPOINT ["requiem-server"]
