# Basic Rust/PHP bridge example

This example runs a Rust `rustdge` server and a Dockerized PHP Pest test suite
that calls it through the official Goridge PHP client.

The compose stack starts one Rust service per codec/transport:

- JSON over TCP: `Catalog.List`
- JSON over Unix socket: `Orders.Quote`, `Orders.Submit`
- MsgPack over TCP: `Orders.Quote`
- Protobuf over TCP: `Greeter.Hello`
- Raw over TCP: `Raw.Echo`

Run it from the repository root:

```bash
docker compose -f examples/basic/compose.yml run --rm bridge-tests
```

Then clean up the containers and Unix-socket volume:

```bash
docker compose -f examples/basic/compose.yml down -v
```

The shared Protobuf schema lives in `proto/greeter.proto`. The PHP container
generates PHP classes with `protoc` during image build, while the Rust side uses
matching `prost::Message` DTOs in `rust-server/src/proto.rs`.

The Rust server can also be run directly:

```bash
RUSTDGE_CODEC=json cargo run --manifest-path examples/basic/rust-server/Cargo.toml
```

Supported codecs are selected with `RUSTDGE_CODEC=json`, `msgpack`, `proto`, or
`raw`. `RUSTDGE_ADDR` accepts either a TCP bind address such as `0.0.0.0:6001`
or a Unix socket endpoint such as `unix:///tmp/rustdge.sock`.
