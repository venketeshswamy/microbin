FROM rust:1-bookworm AS build

WORKDIR /app

RUN DEBIAN_FRONTEND=noninteractive apt-get update && \
    apt-get install -y --no-install-recommends \
      ca-certificates \
      tzdata \
      perl \
      pkg-config \
      build-essential && \
    rm -rf /var/lib/apt/lists/*

COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY templates ./templates
COPY .cargo ./.cargo

RUN cargo build --release --locked

FROM debian:bookworm-slim

WORKDIR /app

RUN DEBIAN_FRONTEND=noninteractive apt-get update && \
    apt-get install -y --no-install-recommends \
      ca-certificates \
      tzdata && \
    rm -rf /var/lib/apt/lists/* && \
    mkdir -p /app/pasta_data/attachments /app/pasta_data/public

COPY --from=build /app/target/release/microbin /usr/bin/microbin

EXPOSE 8080

ENTRYPOINT ["microbin"]
