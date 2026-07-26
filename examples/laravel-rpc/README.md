# Laravel RPC Rust app

This example is a small JSON RPC Rust service intended to sit beside a Laravel
application. It uses `rustdge` on the Rust side and the standard
`spiral/goridge` client from Laravel.

The app exposes:

- `App.Ping`
- `Orders.CalculateTotals`

Run the Rust service from the repository root:

```bash
cargo run -p rustdge-laravel-rpc-app
```

By default it binds `127.0.0.1:6020`. Override the endpoint with
`RUSTDGE_ADDR`:

```bash
RUSTDGE_ADDR=0.0.0.0:6020 cargo run -p rustdge-laravel-rpc-app
RUSTDGE_ADDR=unix:///tmp/rustdge-laravel.sock cargo run -p rustdge-laravel-rpc-app
```

Healthcheck:

```bash
cargo run -p rustdge-laravel-rpc-app -- healthcheck
```

Runtime limits use `RUSTDGE_MAX_CLIENTS` (default `256`),
`RUSTDGE_MAX_PAYLOAD_BYTES` (default `67108864`), and
`RUSTDGE_REQUEST_TIMEOUT_MS` (default `30000`). Idle persistent sockets do not
expire at the request deadline. The clock starts with the first frame byte and
covers the remaining read, handler-capacity wait, handler, and response write.
Timed-out synchronous handlers keep one of the bounded handler slots until they
return. Running synchronous Rust code cannot be force-cancelled safely, so
process shutdown waits up to five seconds for blocking handlers before exiting.

Install the PHP client in Laravel:

```bash
composer require spiral/goridge
```

Add the endpoint to `config/services.php`:

```php
'rustdge' => [
    'addr' => env('RUSTDGE_RPC_ADDR', 'tcp://127.0.0.1:6020'),
],
```

Use a small Laravel service wrapper:

```php
<?php

namespace App\Services;

use Spiral\Goridge\RPC\Codec\JsonCodec;
use Spiral\Goridge\RPC\RPC;
use Spiral\Goridge\RPC\RPCInterface;

final class RustdgeClient
{
    private ?RPCInterface $rpc = null;

    private function rpc(): RPCInterface
    {
        return $this->rpc ??= RPC::create(
            config('services.rustdge.addr'),
            new JsonCodec(),
        );
    }

    public function ping(string $message = 'laravel'): array
    {
        return $this->rpc()->call('App.Ping', [
            'message' => $message,
        ]);
    }

    public function calculateTotals(array $payload): array
    {
        return $this->rpc()->call('Orders.CalculateTotals', $payload);
    }
}
```

Example Laravel call:

```php
$totals = app(App\Services\RustdgeClient::class)->calculateTotals([
    'customer_id' => 'cust-1001',
    'discount_bps' => 500,
    'tax_bps' => 825,
    'items' => [
        [
            'sku' => 'consulting-hour',
            'unit_price_cents' => 12500,
            'quantity' => 2,
        ],
    ],
]);
```

For containers, bind the Rust app on `0.0.0.0:6020` and point Laravel at
`tcp://<rust-service-name>:6020`.
