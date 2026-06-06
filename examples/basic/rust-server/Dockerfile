FROM rust:1-slim AS build

WORKDIR /app
COPY . .
RUN cargo build --release --manifest-path examples/basic/rust-server/Cargo.toml

FROM debian:bookworm-slim

COPY --from=build /app/target/release/rustdge-example-server /usr/local/bin/rustdge-example-server

ENTRYPOINT ["rustdge-example-server"]
