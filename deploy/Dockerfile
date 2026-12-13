# syntax=docker/dockerfile:1.7
# The ComVOIP server image. Build from the repository root:
#   docker build -f deploy/Dockerfile -t comvoip .
# Behind a TLS-intercepting proxy, pass its CA bundle:
#   docker build --secret id=cacert,src=/path/to/ca.pem -f deploy/Dockerfile .

FROM rust:1.97-slim-trixie AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN --mount=type=secret,id=cacert,required=false \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    if [ -f /run/secrets/cacert ]; then export CARGO_HTTP_CAINFO=/run/secrets/cacert; fi; \
    cargo build --release --locked -p comvoip-server \
    && cp target/release/comvoipd /comvoipd

# The engine as WebAssembly for the web app, with the wasm-bindgen CLI at
# the version Cargo.lock pins.
FROM build AS wasm
COPY scripts scripts
COPY web/scripts web/scripts
RUN --mount=type=secret,id=cacert,required=false \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    if [ -f /run/secrets/cacert ]; then \
      export CARGO_HTTP_CAINFO=/run/secrets/cacert SSL_CERT_FILE=/run/secrets/cacert; fi; \
    rustup target add wasm32-unknown-unknown \
    && cargo install --locked wasm-bindgen-cli --version 0.2.130 \
    && sh web/scripts/build-wasm.sh

# The web app. Packages install without running their scripts.
FROM node:22-slim AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN --mount=type=secret,id=cacert,required=false \
    if [ -f /run/secrets/cacert ]; then export NODE_EXTRA_CA_CERTS=/run/secrets/cacert; fi; \
    npm ci --ignore-scripts
COPY web ./
COPY --from=wasm /src/web/src/wasm src/wasm
RUN npx tsc --noEmit && npx vite build && sh scripts/compress.sh

# The server makes no outbound TLS connections, so the image needs no CA
# certificates; it runs as an unprivileged user with no home or shell.
FROM debian:trixie-slim AS runtime
# Attachments' files; a volume mounted here takes this owner.
RUN install -d -o 10001 -g 10001 /var/lib/comvoip/media
USER 10001:10001
ENV COMVOIP_LISTEN=0.0.0.0:8080
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=6s --start-period=20s --retries=3 \
    CMD ["/usr/local/bin/comvoipd", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/comvoipd"]
CMD ["serve"]

# A binary already built on the host (same glibc or older), for local tests:
#   docker build --target prebuilt -f deploy/Dockerfile .
FROM runtime AS prebuilt
COPY --chmod=0755 target/release/comvoipd /usr/local/bin/comvoipd

FROM runtime AS release
COPY --from=web /src/web/dist /usr/share/comvoip/web
COPY --from=build --chmod=0755 /comvoipd /usr/local/bin/comvoipd
