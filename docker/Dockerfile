FROM rust:1.85-slim AS builder
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --release --bin nxc-service --bin nxc

FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --no-create-home nxc \
    && mkdir -p /data \
    && chown nxc:nxc /data
COPY --from=builder /src/target/release/nxc-service /usr/local/bin/nxc-service
COPY --from=builder /src/target/release/nxc /usr/local/bin/nxc
USER nxc
ENV NXC_BIND_ADDR=0.0.0.0:8080
ENV NXC_WORK_DIR=/data
VOLUME ["/data"]
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/nxc-service"]
