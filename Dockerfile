# Molecule MVP — Docker check image
#
# Builds the Electron app + Rust AAA engine from source and runs the
# headless verification (engine smoke test + Electron start under Xvfb).
# This image does NOT serve a GUI: Electron cannot show a window from a
# container without X forwarding. To use the app, run it natively
# (see DOCKER_CHECK.md). `docker compose up --build` proves the MVP
# builds and starts; that is the check this image exists for.
FROM node:24-bookworm

# Rust toolchain + native build tools + Electron runtime deps + Xvfb.
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl git \
    build-essential pkg-config libssl-dev \
    libsecret-1-dev libdbus-1-dev \
    libnss3 libatk1.0-0 libatk-bridge2.0-0 libatspi2.0-0 \
    libcups2 libdrm2 libxkbcommon0 libxcomposite1 libxdamage1 \
    libxfixes3 libxrandr2 libgbm1 libasound2 libpango-1.0-0 libcairo2 \
    libgtk-3-0 libnotify4 libxss1 libxtst6 xdg-utils libxcb1 \
    libxcursor1 libxi6 libxinerama1 libxrender1 libxext6 \
    xvfb xauth \
  && rm -rf /var/lib/apt/lists/*

# Rust (stable) via rustup.
RUN curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs \
    | sh -s -- -y --default-toolchain stable --profile minimal
ENV PATH="/root/.cargo/bin:${PATH}"

WORKDIR /app

# Dependencies first (cached layer): package.json + lockfile.
COPY package.json package-lock.json ./
RUN npm ci --no-audit --no-fund

# Application source (see .dockerignore for what is excluded).
COPY rust ./rust
COPY examples ./examples
COPY docs/schema/openapi.yaml ./docs/schema/openapi.yaml
COPY src ./src
COPY scripts ./scripts
COPY index.html vite.config.ts tsconfig.json tsconfig.node.json ./
COPY python-sdk ./python-sdk
COPY docs ./docs
COPY README.md DOCKER_CHECK.md ./

# Build the Rust engine, then the Electron app (copy-engine embeds the
# engine binary into dist/engine/).
RUN cargo build --release --manifest-path rust/Cargo.toml \
  && npm run build

# Fresh throwaway data dir per check run; nothing persists.
ENV MOLECULE_DATA_DIR=/tmp/molecule-data
ENV ELECTRON_DISABLE_SANDBOX=1

CMD ["bash", "scripts/docker-check.sh"]
