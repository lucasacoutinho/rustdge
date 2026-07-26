# Rust server for the basic bridge example

This is a small Tokio server used by `examples/basic` to exercise the Rust/PHP
bridge through multiple codecs and transports.

The JSON and MsgPack modes expose application methods backed by typed DTOs and
services:

- `Catalog.List({ category?: string })`
- `Orders.Quote({ customer_id, items, coupon? })`
- `Orders.Submit({ customer_id, email, items, coupon? })`

`Orders.Quote` and `Orders.Submit` return Rust `Result` values. Domain errors
are encoded as Goridge error frames and surface as PHP client exceptions.

The Protobuf mode exposes `Greeter.Hello` with messages from
`../proto/greeter.proto`. The Raw mode exposes `Raw.Echo`.

Run it from the repository root:

```bash
RUSTDGE_CODEC=json cargo run --manifest-path examples/basic/rust-server/Cargo.toml
```

By default it listens on `0.0.0.0:6001`.

Override the TCP bind address when needed:

```bash
RUSTDGE_ADDR=127.0.0.1:6001 RUSTDGE_CODEC=msgpack cargo run --manifest-path examples/basic/rust-server/Cargo.toml
```

Use a Unix socket by giving `RUSTDGE_ADDR` a `unix://` endpoint:

```bash
RUSTDGE_ADDR=unix:///tmp/rustdge.sock RUSTDGE_CODEC=json cargo run --manifest-path examples/basic/rust-server/Cargo.toml
```

Run the Dockerized PHP bridge tests:

```bash
docker compose -f examples/basic/compose.yml run --rm bridge-tests
```

Runtime limits can also be tuned with environment variables:

- `RUSTDGE_MAX_CLIENTS`, default `1024`
- `RUSTDGE_MAX_PAYLOAD_BYTES`, default `67108864`
- `RUSTDGE_REQUEST_TIMEOUT_MS`, default `30000`

Idle persistent connections do not consume the request timeout. The deadline
starts when the first frame byte arrives and covers the remaining frame read,
handler-capacity wait, synchronous handler, and response write. Blocking
handlers are limited to `RUSTDGE_MAX_CLIENTS`; if a request times out, its
handler keeps that slot until the synchronous function actually returns.
Running synchronous Rust code cannot be force-cancelled safely, so process
shutdown waits up to five seconds for blocking handlers before exiting.

The example is split like a normal Rust application:

- `config.rs` reads runtime configuration.
- `server.rs` owns the Tokio TCP and Unix-socket listener/task lifecycle.
- `rpc/` maps external method names to service methods.
- `domain.rs` contains request/response DTOs and domain errors.
- `proto.rs` contains the Rust Protobuf DTOs used by the Protobuf codec.
- `services/` contains one file per service.

Services own their route metadata with `#[rustdge::rpc_service]`:

```rust
#[rustdge::rpc_service]
impl OrderService {
    #[rpc(method = "Orders.Quote")]
    pub fn quote(&self, request: QuoteOrderRequest) -> Result<QuoteOrderResponse, AppError> {
        // ...
    }
}
```

The generated `register_rpc` method calls `register_service` or
`register_service_result`, so the method-pointer registration API remains the
runtime path.
