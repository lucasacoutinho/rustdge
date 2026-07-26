# rustdge

`rustdge` is a Rust implementation of Goridge-compatible frame, relay, codec,
RPC client, and RPC server primitives. It is intended for Rust services that
need to communicate with PHP clients using the same protocol family used by
RoadRunner/Goridge.

The crate supports:

- Goridge v4-style frame parsing and writing
- JSON, MsgPack, Protobuf, and Raw RPC payloads
- synchronous relays over streams, sockets, and pipes
- optional Tokio async relay support with the `tokio` feature
- typed RPC server registration
- `#[rustdge::rpc_service]` service registration helpers

With the `tokio` feature, `RpcServer::serve_once_async` runs synchronous
handlers on Tokio's blocking pool instead of the async executor. A shared
per-server limit of 256 bounds handlers that outlive a cancelled request;
`RpcServer::with_async_handler_limit` can set a different non-zero limit.

The Gob protocol flag and `GobCodec` marker remain available for compatibility,
but Gob encoding and decoding return `CodecError::GobDecoderUnavailable`.
The only available Rust Gob implementation can panic on peer-controlled input
and depends on obsolete compiler internals, so rustdge does not expose it as a
runtime codec. Incoming Gob streams are still structurally checked so malformed
or concatenated top-level values are rejected deterministically.

## Install

```toml
[dependencies]
rustdge = "0.2"
```

Enable Tokio support when serving async transports:

```toml
[dependencies]
rustdge = { version = "0.2", features = ["tokio"] }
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
