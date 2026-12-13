# Build on the host CPU architecture ($BUILDPLATFORM) and cross-compile for each target.
# This avoids slow QEMU emulation for Rust/C builds and only pulls one builder image.
FROM --platform=$BUILDPLATFORM ghcr.io/rust-cross/cargo-zigbuild:latest AS build

ARG TARGETARCH
ARG TARGETVARIANT

WORKDIR /app

RUN case "${TARGETARCH}/${TARGETVARIANT}" in \
      amd64/*)  echo "x86_64-unknown-linux-gnu.2.36" > /tmp/target ;; \
      arm64/*)  echo "aarch64-unknown-linux-gnu.2.36" > /tmp/target ;; \
      arm/v7)   echo "armv7-unknown-linux-gnueabihf.2.36" > /tmp/target ;; \
      386/*)    echo "i686-unknown-linux-gnu.2.36" > /tmp/target ;; \
      *)        echo "Unsupported platform: ${TARGETARCH}/${TARGETVARIANT}" && exit 1 ;; \
    esac && \
    RUST_TARGET="$(cat /tmp/target | cut -d. -f1)" && \
    rustup target add "$RUST_TARGET" && \
    echo "$RUST_TARGET" > /tmp/rust_target

COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY templates ./templates

RUN --mount=type=cache,id=cargo-registry,sharing=locked,target=/usr/local/cargo/registry \
    --mount=type=cache,id=cargo-target-${TARGETARCH},target=/app/target \
    ZIG_TARGET="$(cat /tmp/target)" && \
    RUST_TARGET="$(cat /tmp/rust_target)" && \
    cargo zigbuild --release --locked --target "$ZIG_TARGET" && \
    cp "/app/target/${RUST_TARGET}/release/microbin" /usr/local/bin/microbin

FROM debian:bookworm-slim

WORKDIR /app

RUN DEBIAN_FRONTEND=noninteractive apt-get update && \
    apt-get install -y --no-install-recommends \
      ca-certificates \
      tzdata && \
    rm -rf /var/lib/apt/lists/* && \
    mkdir -p /app/pasta_data/attachments /app/pasta_data/public

COPY --from=build /usr/local/bin/microbin /usr/bin/microbin

EXPOSE 8080

ENTRYPOINT ["microbin"]
