FROM rust:1.96.0-bookworm AS build
WORKDIR /workspace
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/workspace/target cargo build --locked --release -j 3 -p maana-server && cp target/release/maana-server /maana-server

FROM postgres:17-bookworm
ENTRYPOINT []
COPY --from=build /maana-server /usr/local/bin/
USER 65534:65534
CMD ["maana-server","serve"]
