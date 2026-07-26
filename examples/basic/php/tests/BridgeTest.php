<?php

declare(strict_types=1);

use Rustdge\Bridge\Proto\HelloRequest;
use Rustdge\Bridge\Proto\HelloResponse;
use Spiral\Goridge\RPC\Codec\JsonCodec;
use Spiral\Goridge\RPC\Codec\MsgpackCodec;
use Spiral\Goridge\RPC\Codec\ProtobufCodec;
use Spiral\Goridge\RPC\Codec\RawCodec;
use Spiral\Goridge\RPC\CodecInterface;
use Spiral\Goridge\RPC\Exception\ServiceException;
use Spiral\Goridge\RPC\RPC;
use Spiral\Goridge\RPC\RPCInterface;

function bridge_rpc(string $addr, ?CodecInterface $codec = null): RPCInterface
{
    return RPC::create($addr, $codec ?? new JsonCodec());
}

function bridge_addr(string $key, string $default): string
{
    $value = getenv($key);

    return $value === false || $value === '' ? $default : $value;
}

it('calls the JSON catalog over TCP', function (): void {
    $rpc = bridge_rpc(bridge_addr('RUSTDGE_JSON_TCP_ADDR', 'tcp://rust-server-json-tcp:6001'));

    $result = $rpc->call('Catalog.List', [
        'category' => 'gear',
    ]);

    expect($result['products'])
        ->toHaveCount(2)
        ->and($result['products'][0]['sku'])
        ->toBe('mug-rpc');
});

it('keeps the JSON connection usable after a request decode error', function (): void {
    $rpc = bridge_rpc(bridge_addr('RUSTDGE_JSON_TCP_ADDR', 'tcp://rust-server-json-tcp:6001'));

    expect(fn() => $rpc->call('Catalog.List', 'wrong request shape'))
        ->toThrow(ServiceException::class, 'failed to decode request body');

    $result = $rpc->call('Catalog.List', [
        'category' => 'books',
    ]);

    expect($result['products'])
        ->toHaveCount(1)
        ->and($result['products'][0]['sku'])
        ->toBe('book-rust');
});

it('calls the JSON order flow over a Unix socket and surfaces service errors', function (): void {
    $rpc = bridge_rpc(bridge_addr('RUSTDGE_JSON_UNIX_ADDR', 'unix:///run/rustdge/json.sock'));
    $cart = [
        ['sku' => 'book-rust', 'quantity' => 1],
        ['sku' => 'stickers-goridge', 'quantity' => 2],
    ];

    $quote = $rpc->call('Orders.Quote', [
        'customer_id' => 'cust-demo-001',
        'items' => $cart,
        'coupon' => 'RUST10',
    ]);

    expect($quote['total_cents'])->toBe(5218);

    expect(fn() => $rpc->call('Orders.Submit', [
        'customer_id' => 'cust-demo-002',
        'email' => 'missing-at-sign',
        'items' => [
            ['sku' => 'mug-rpc', 'quantity' => 1],
        ],
        'coupon' => null,
    ]))->toThrow(ServiceException::class, 'email address is invalid');
});

it('calls the MsgPack order quote over TCP', function (): void {
    $rpc = bridge_rpc(
        bridge_addr('RUSTDGE_MSGPACK_ADDR', 'tcp://rust-server-msgpack:6002'),
        new MsgpackCodec(),
    );

    $quote = $rpc->call('Orders.Quote', [
        'customer_id' => 'cust-demo-001',
        'items' => [
            ['sku' => 'book-rust', 'quantity' => 1],
            ['sku' => 'stickers-goridge', 'quantity' => 2],
        ],
        'coupon' => 'RUST10',
    ]);

    expect($quote['subtotal_cents'])
        ->toBe(5797)
        ->and($quote['total_cents'])
        ->toBe(5218);
});

it('calls the Protobuf greeter over TCP', function (): void {
    $rpc = bridge_rpc(
        bridge_addr('RUSTDGE_PROTO_ADDR', 'tcp://rust-server-proto:6003'),
        new ProtobufCodec(),
    );
    $request = new HelloRequest();
    $request->setName('Antony');

    $response = $rpc->call('Greeter.Hello', $request, HelloResponse::class);

    expect($response)
        ->toBeInstanceOf(HelloResponse::class)
        ->and($response->getMessage())
        ->toBe('Hello, Antony from rustdge');
});

it('calls the Raw echo service over TCP', function (): void {
    $rpc = bridge_rpc(
        bridge_addr('RUSTDGE_RAW_ADDR', 'tcp://rust-server-raw:6004'),
        new RawCodec(),
    );

    $response = $rpc->call('Raw.Echo', 'ping');

    expect($response)->toBe('ping from rustdge');
});
