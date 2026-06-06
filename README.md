# rustdge

`rustdge` is a Rust implementation of Goridge-compatible frame, relay, codec,
RPC client, and RPC server primitives. It is intended for Rust services that
need to communicate with PHP clients using the same protocol family used by
RoadRunner/Goridge.

The crate supports:

- Goridge v4-style frame parsing and writing
- JSON, MsgPack, Protobuf, Raw, and Gob RPC payloads
- synchronous relays over streams, sockets, and pipes
- optional Tokio async relay support with the `tokio` feature
- typed RPC server registration
- `#[rustdge::rpc_service]` service registration helpers

## Install

```toml
[dependencies]
rustdge = "0.1"
```

Enable Tokio support when serving async transports:

```toml
[dependencies]
rustdge = { version = "0.1", features = ["tokio"] }
```

## Example

```rust
use rustdge::{Codec, RpcServer};

let mut server = RpcServer::new(Codec::Json);

server.register("App.Hi", |name: String| -> String {
    format!("Hello, {name} from rustdge")
});
```

For a more complete Rust/PHP bridge test app, see `examples/basic`.

## Tests

```bash
cargo fmt -- --check
cargo test --workspace
cargo clippy --workspace --all-features --all-targets -- -D warnings
docker compose -f examples/basic/compose.yml run --rm --build bridge-tests
docker compose -f examples/basic/compose.yml down -v
```

## License

MIT.
