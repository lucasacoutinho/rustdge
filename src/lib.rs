pub mod codec;
pub mod frame;
pub mod relay;
pub mod rpc;
pub mod server;

pub use rustdge_macros::rpc_service;

pub use codec::{
    Codec, CodecError, CodecKind, GobCodec, Marshal, ProtoCodec, RawCodec, Unmarshal, WireCodec,
};
pub use frame::{
    BASE_HEADER_LEN, BASE_HEADER_WORDS, DEFAULT_MAX_PAYLOAD_SIZE, OPTIONS_MAX, OPTIONS_MAX_SIZE,
    VERSION_1, WORD,
};
pub use frame::{
    Flags, Frame, FrameError, Header, StreamFlags, build_frame, build_frame_with_stream_flags,
    build_header, build_header_with_stream_flags, header_words, pack_byte0, parse_frame,
    parse_header, read_frame, read_frame_with_max_payload_size, verify_crc32, write_frame,
    write_frame_parts,
};
#[cfg(feature = "tokio")]
pub use frame::{
    read_frame_async, read_frame_async_with_max_payload_size, write_frame_async,
    write_frame_parts_async,
};
#[cfg(feature = "tokio")]
pub use relay::{AsyncRelay, AsyncSocketRelay};
pub use relay::{PipeRelay, Relay, SocketRelay, StreamRelay};
pub use rpc::{RpcClient, RpcError};
pub use server::{
    DEFAULT_ASYNC_HANDLER_LIMIT, Request, RpcServer, ServerError, decode_request,
    encode_error_response, encode_response, invoke, invoke_result,
};
