# rustdge examples

## Basic Rust/PHP bridge

The basic example runs a real Rust server application behind the Goridge bridge
and verifies it from PHP with Pest. It covers:

- JSON RPC over TCP
- JSON RPC over Unix sockets
- MsgPack RPC over TCP
- Protobuf RPC over TCP
- Raw RPC over TCP

Run the full bridge test suite from the repository root:

```bash
docker compose -f examples/basic/compose.yml run --rm bridge-tests
```

Clean up the example containers and shared Unix-socket volume when done:

```bash
docker compose -f examples/basic/compose.yml down -v
```

The PHP container installs `spiral/goridge`, generates Protobuf PHP classes
from `examples/basic/proto/greeter.proto`, and runs the Pest tests in
`examples/basic/php/tests`.

The Rust server can also run on the host:

```bash
cargo run --manifest-path examples/basic/rust-server/Cargo.toml
```

The Rust server uses the same `rustdge` server API an application would use:
Tokio TCP and Unix-socket lifecycle in `server.rs`, typed RPC registration under
`rpc/`, DTOs in `domain.rs`, and catalog/order business logic under `services/`.

Each service owns its route metadata with `#[rustdge::rpc_service]`, and the
generated `register_rpc` method still calls the plain method-pointer API:

```rust
#[rustdge::rpc_service]
impl OrderService {
    #[rpc(method = "Orders.Quote")]
    pub fn quote(&self, request: QuoteOrderRequest) -> Result<QuoteOrderResponse, AppError> {
        // ...
    }
}
```
