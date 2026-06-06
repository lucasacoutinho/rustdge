use std::io::Cursor;

use criterion::{BatchSize, Criterion, Throughput, black_box, criterion_group, criterion_main};
use rustdge::{
    Codec, Flags, Frame, GobCodec, Marshal, ProtoCodec, RawCodec, RpcServer, StreamRelay,
    VERSION_1, WireCodec,
};
use serde::{Deserialize, Serialize};
use serde_schema_derive::SchemaSerialize;

#[derive(Debug, Deserialize, Serialize, SchemaSerialize)]
struct GreetingRequest {
    #[serde(rename = "Name")]
    name: String,
}

#[derive(Debug, Deserialize, Serialize, SchemaSerialize)]
struct GreetingResponse {
    #[serde(rename = "Message")]
    message: String,
}

#[derive(Clone, PartialEq, prost::Message)]
struct ProtoGreetingRequest {
    #[prost(string, tag = "1")]
    name: String,
}

#[derive(Clone, PartialEq, prost::Message)]
struct ProtoGreetingResponse {
    #[prost(string, tag = "1")]
    message: String,
}

fn request_frame(seq: u32, method: &str, flags: Flags, body: &[u8]) -> Frame {
    let mut payload = Vec::with_capacity(method.len() + body.len());
    payload.extend_from_slice(method.as_bytes());
    payload.extend_from_slice(body);

    Frame::new(VERSION_1, flags, vec![seq, method.len() as u32], payload)
}

fn benchmark_server<A, Res, M, F>(
    c: &mut Criterion,
    name: &str,
    marshaller: M,
    method: &'static str,
    request: &A,
    handler: F,
) where
    A: 'static,
    Res: 'static,
    M: Clone
        + Send
        + Sync
        + 'static
        + Marshal<A>
        + rustdge::Unmarshal<A>
        + Marshal<Res>
        + WireCodec,
    F: Fn(A) -> Res + Send + Sync + 'static,
{
    let body = marshaller.marshal(request).unwrap();
    let request = request_frame(1, method, marshaller.flag(), &body).to_bytes();

    let mut server = RpcServer::new(marshaller);
    server.register(method, handler);

    let mut group = c.benchmark_group(format!("rpc/{name}_server"));
    group.throughput(Throughput::Bytes(request.len() as u64));

    group.bench_function("serve_once", |b| {
        b.iter_batched(
            || StreamRelay::new(Cursor::new(request.clone())),
            |mut relay| {
                server.serve_once(&mut relay).unwrap();
                black_box(relay.into_inner());
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

fn rpc(c: &mut Criterion) {
    let request = GreetingRequest {
        name: "Antony".to_string(),
    };

    benchmark_server(
        c,
        "json",
        Codec::Json,
        "App.Hi",
        &request,
        |request: GreetingRequest| GreetingResponse {
            message: format!("Hello, {} from rustdge", request.name),
        },
    );

    benchmark_server(
        c,
        "msgpack",
        Codec::MsgPack,
        "App.Hi",
        &request,
        |request: GreetingRequest| GreetingResponse {
            message: format!("Hello, {} from rustdge", request.name),
        },
    );

    let request = ProtoGreetingRequest {
        name: "Antony".to_string(),
    };

    benchmark_server(
        c,
        "protobuf",
        ProtoCodec,
        "App.Hi",
        &request,
        |request: ProtoGreetingRequest| ProtoGreetingResponse {
            message: format!("Hello, {} from rustdge", request.name),
        },
    );

    let request = b"Antony".to_vec();

    benchmark_server(
        c,
        "raw",
        RawCodec,
        "App.Raw",
        &request,
        |mut request: Vec<u8>| {
            request.extend_from_slice(b" from rustdge");
            request
        },
    );

    let request = GreetingRequest {
        name: "Antony".to_string(),
    };

    benchmark_server(
        c,
        "gob",
        GobCodec,
        "App.Hi",
        &request,
        |request: GreetingRequest| GreetingResponse {
            message: format!("Hello, {} from rustdge", request.name),
        },
    );
}

criterion_group!(benches, rpc);
criterion_main!(benches);
