use std::io::Cursor;

use criterion::{BatchSize, Criterion, Throughput, black_box, criterion_group, criterion_main};
use rustdge::{Flags, Frame, StreamFlags, VERSION_1, read_frame};

fn benchmark_frame_size(c: &mut Criterion, payload_size: usize) {
    let payload = vec![b'x'; payload_size];
    let frame = Frame::with_stream_flags(
        VERSION_1,
        Flags::CODEC_RAW,
        StreamFlags::empty(),
        vec![1, 7],
        payload,
    );
    let encoded = frame.to_bytes();
    let encoded_len = encoded.len();

    let mut group = c.benchmark_group(format!("frame/{payload_size}_bytes"));
    group.throughput(Throughput::Bytes(payload_size as u64));

    group.bench_function("to_bytes", |b| {
        b.iter(|| black_box(frame.to_bytes()));
    });

    group.bench_function("write_to_vec", |b| {
        b.iter_batched(
            || Vec::with_capacity(encoded_len),
            |mut output| {
                frame.write_to(&mut output).unwrap();
                black_box(output);
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("read_frame", |b| {
        b.iter_batched(
            || Cursor::new(encoded.as_slice()),
            |mut input| {
                let parsed = read_frame(&mut input).unwrap();
                black_box(parsed);
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

fn frame(c: &mut Criterion) {
    benchmark_frame_size(c, 1024);
    benchmark_frame_size(c, 64 * 1024);
}

criterion_group!(benches, frame);
criterion_main!(benches);
