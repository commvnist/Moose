# syntax=docker/dockerfile:1.7
# The Moose server image. Build from the repository root:
#   docker build -f deploy/Dockerfile -t moose .
# Behind a TLS-intercepting proxy, pass its CA bundle:
#   docker build --secret id=cacert,src=/path/to/ca.pem -f deploy/Dockerfile .
#
# A release's files come from the `artifacts` stage, built the same way
# from the same commit to the same bytes (scripts/release.sh). The base
# images are pinned by digest, so a rebuild uses the same toolchains;
# move a digest only with the tag beside it.

FROM rust:1.97-slim-trixie@sha256:8e8cf8f7fd54a2d23d5a743b3a03f56e26b6c774276c33fa0595111704ebb15c AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN --mount=type=secret,id=cacert,required=false \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    if [ -f /run/secrets/cacert ]; then export CARGO_HTTP_CAINFO=/run/secrets/cacert; fi; \
    cargo build --release --locked -p moose-server \
    && cp target/release/moosed /moosed

# The bot program, which a release offers to download.
FROM build AS bot
RUN --mount=type=secret,id=cacert,required=false \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    if [ -f /run/secrets/cacert ]; then export CARGO_HTTP_CAINFO=/run/secrets/cacert; fi; \
    cargo build --release --locked -p moose-bot \
    && cp target/release/moose-bot /moose-bot

# moose-host, the program for whoever runs a server: one file that needs no
# library of the machine. It holds the keys that sign releases.
FROM build AS host
COPY deploy/release-signers deploy/
COPY scripts/host-build.sh scripts/
RUN --mount=type=secret,id=cacert,required=false \
    --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    if [ -f /run/secrets/cacert ]; then export CARGO_HTTP_CAINFO=/run/secrets/cacert; fi; \
    sh scripts/host-build.sh /moose-host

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
FROM node:22-slim@sha256:bb1bfa8eeb0ecbb463fc52f1b689d147b73f53cc57ab6cf0d22eb27504e27070 AS web
WORKDIR /src/web
COPY web/package.json web/package-lock.json ./
RUN --mount=type=secret,id=cacert,required=false \
    if [ -f /run/secrets/cacert ]; then export NODE_EXTRA_CA_CERTS=/run/secrets/cacert; fi; \
    npm ci --ignore-scripts
COPY web ./
# What the tests share with the desktop app: their types are checked too.
COPY scripts/mutate.mjs scripts/mutate.d.mts /src/scripts/
COPY --from=wasm /src/web/src/wasm src/wasm
RUN npx tsc --noEmit && npx vite build && sh scripts/compress.sh
# The web app as one archive, the same bytes from any build of a commit:
# names sorted, owners and times fixed (to the commit's time).
ARG SOURCE_DATE_EPOCH=0
RUN tar --sort=name --mtime="@${SOURCE_DATE_EPOCH}" --owner=0 --group=0 --numeric-owner \
      -C dist -cf - . | gzip -9 -n > /moose-web.tar.gz
# And what a server sends of it, for whoever checks one.
COPY scripts/web-files.sh /src/scripts/
RUN sh /src/scripts/web-files.sh dist /

# The server carries the CA certificates it checks push services against in
# its own program, so the image needs none; it runs as an unprivileged user.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS base

# age (https://age-encryption.org, BSD-3-Clause), with which moose-host
# encrypts backups and opens them. The archives are the ones its maker
# published for 1.4.0, by their SHA-256. Whoever moves them to another version
# first checks the new ones' Sigsum proofs, as docs/releases.md says.
FROM base AS age-amd64
ADD --checksum=sha256:63d2f666efd5456eff86c956449ecb322f2b6eb6c5a5af4714ebb318650867cd \
    https://github.com/FiloSottile/age/releases/download/v1.4.0/age-v1.4.0-linux-amd64.tar.gz /age.tar.gz
FROM base AS age-arm64
ADD --checksum=sha256:2d6f8a8c3eb30f365103993601a71fce71e57eeccf6a4c43c42192f899eab436 \
    https://github.com/FiloSottile/age/releases/download/v1.4.0/age-v1.4.0-linux-arm64.tar.gz /age.tar.gz
# Its two programs and its licence, also as one archive: a server that holds
# at a version without them, or a new machine, takes them from that.
FROM age-${TARGETARCH} AS age
RUN tar -xzf /age.tar.gz --no-same-owner -C / age/age age/age-keygen age/LICENSE \
    && chmod 0755 /age/age /age/age-keygen && chmod 0644 /age/LICENSE \
    && tar --format=gnu --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -C /age -cf - age age-keygen LICENSE \
      | gzip -9 -n > /moose-age.tar.gz

FROM scratch AS age-file
COPY --from=age /moose-age.tar.gz /moose-age.tar.gz

# What a server that its owner builds takes from beside its compose.yaml, for
# `docker build --target built -o deploy`.
FROM scratch AS built
COPY --from=host /moose-host /moose-host-linux-amd64
COPY --from=age-file / /

FROM base AS runtime
COPY --from=age /age/age /age/age-keygen /usr/local/bin/
COPY --from=age /age/LICENSE /usr/share/doc/age/LICENSE
# Attachments' files; a volume mounted here takes this owner.
RUN install -d -o 10001 -g 10001 /var/lib/moose/media
USER 10001:10001
ENV MOOSE_LISTEN=0.0.0.0:8080
EXPOSE 8080
HEALTHCHECK --interval=10s --timeout=6s --start-period=20s --retries=3 \
    CMD ["/usr/local/bin/moosed", "healthcheck"]
ENTRYPOINT ["/usr/local/bin/moosed"]
CMD ["serve"]

# A binary already built on the host (same glibc or older), for local tests:
#   docker build --target prebuilt -f deploy/Dockerfile .
FROM runtime AS prebuilt
COPY --chmod=0755 target/release/moosed /usr/local/bin/moosed

FROM runtime AS release
COPY --from=web /src/web/dist /usr/share/moose/web
COPY --from=build --chmod=0755 /moosed /usr/local/bin/moosed

# The `release` image as one file for `docker load`, the same bytes from any
# build of a commit: put together here, since what Docker saves holds the
# time of the build. Its settings are those of `runtime` above; change both.
# The first layer has no times of its own, so releases on the same base
# share it on a server's disk.
FROM runtime AS image
USER 0
ARG SOURCE_DATE_EPOCH=0
COPY Cargo.toml /src/
RUN --mount=type=bind,from=runtime,target=/runtime \
    --mount=type=bind,from=release,target=/release <<'EOF'
set -eu
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' /src/Cargo.toml | head -n 1)"
mkdir /image && cd /image
pack() { tar --format=gnu --sort=name --owner=0 --group=0 --numeric-owner "$@"; }
# The base keeps its owners.
tar --format=gnu --sort=name --mtime=@0 --numeric-owner -C /runtime -cf base.tar .
pack --mtime="@$SOURCE_DATE_EPOCH" -C /release -cf moose.tar usr/local/bin/moosed usr/share/moose
sum() { sha256sum "$1" | cut -d' ' -f1; }
cat > config.json <<JSON
{"architecture":"amd64","os":"linux","created":"$(date -u -d "@$SOURCE_DATE_EPOCH" +%FT%TZ)",
"config":{"User":"10001:10001","WorkingDir":"/","ExposedPorts":{"8080/tcp":{}},
"Env":["PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin","MOOSE_LISTEN=0.0.0.0:8080"],
"Healthcheck":{"Test":["CMD","/usr/local/bin/moosed","healthcheck"],"Interval":10000000000,"Timeout":6000000000,"StartPeriod":20000000000,"Retries":3},
"Entrypoint":["/usr/local/bin/moosed"],"Cmd":["serve"]},
"rootfs":{"type":"layers","diff_ids":["sha256:$(sum base.tar)","sha256:$(sum moose.tar)"]},
"history":[{"created_by":"runtime"},{"created_by":"release"}]}
JSON
echo "[{\"Config\":\"config.json\",\"RepoTags\":[\"moose-release:$version\"],\"Layers\":[\"base.tar\",\"moose.tar\"]}]" > manifest.json
pack --mtime="@$SOURCE_DATE_EPOCH" -cf - manifest.json config.json base.tar moose.tar | gzip -9 -n > /moose-image-linux-amd64.tar.gz
EOF

# A release's files that are built, for `docker build --target artifacts
# --output type=local,dest=<dir>`: the server and the bot program for
# linux/amd64, moose-host, the web app and what a server sends of it, the image
# that holds server and web app, and age.
FROM scratch AS artifacts
COPY --from=build /moosed /moosed-linux-amd64
COPY --from=bot /moose-bot /moose-bot-linux-amd64
COPY --from=host /moose-host /moose-host-linux-amd64
COPY --from=web /moose-web.tar.gz /moose-web.files /moose-web.headers /
COPY --from=image /moose-image-linux-amd64.tar.gz /moose-image-linux-amd64.tar.gz
COPY --from=age-file / /

# What a build makes that names no stage is the last one: the server image.
FROM release
