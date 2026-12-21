# The Rust server and the WebAssembly front end it serves.
# Build from the repository root: docker build -f rust/Dockerfile .
FROM rust:1.97.0-slim-bookworm AS build

RUN cargo install wasm-bindgen-cli --version 0.2.130 --locked

WORKDIR /app
COPY rust ./rust
# The front end compiles in the translations the React app uses.
COPY src/lib/i18n/locales ./src/lib/i18n/locales
RUN rust/crates/web/build.sh
RUN cd rust && cargo build --release --locked -p maplespire-server

# glibc and CA certificates, no shell or package manager; runs as non-root.
FROM gcr.io/distroless/cc-debian12:nonroot

COPY --from=build /app/rust/target/release/maplespire-server /usr/local/bin/maplespire-server
COPY --from=build /app/rust/dist /srv/web

ENV PORT=3002 WEB_DIST=/srv/web
EXPOSE 3002

# Its own liveness only; the Node server has its own probe.
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["maplespire-server", "health"]

ENTRYPOINT ["maplespire-server"]
