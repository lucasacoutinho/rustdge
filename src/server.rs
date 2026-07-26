use std::collections::HashMap;
use std::str::Utf8Error;
use std::sync::Arc;

use crate::{
    codec::{CodecError, Marshal, Unmarshal, WireCodec, codec_flags},
    frame::{Flags, Frame, FrameError, VERSION_1},
    relay::Relay,
};

pub const DEFAULT_ASYNC_HANDLER_LIMIT: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request<'a> {
    pub seq: u32,
    pub method: &'a str,
    pub args: &'a [u8],
    pub flags: Flags,
}

#[derive(Debug)]
pub enum ServerError {
    Malformed(&'static str),
    MethodName(Utf8Error),
    Codec(CodecError),
    Frame(FrameError),
    MethodNotFound(String),
    #[cfg(feature = "tokio")]
    HandlerTask(tokio::task::JoinError),
    #[cfg(feature = "tokio")]
    HandlerCapacityClosed,
}

impl From<Utf8Error> for ServerError {
    fn from(err: Utf8Error) -> Self {
        ServerError::MethodName(err)
    }
}

impl From<CodecError> for ServerError {
    fn from(err: CodecError) -> Self {
        ServerError::Codec(err)
    }
}

impl From<FrameError> for ServerError {
    fn from(err: FrameError) -> Self {
        ServerError::Frame(err)
    }
}

type Handler =
    Arc<dyn for<'request> Fn(&Request<'request>) -> Result<Frame, ServerError> + Send + Sync>;

#[derive(Clone)]
pub struct RpcServer<M> {
    marshaller: M,
    handlers: HashMap<String, Handler>,
    #[cfg(feature = "tokio")]
    async_handler_slots: Arc<tokio::sync::Semaphore>,
}

impl<M> RpcServer<M> {
    pub fn new(marshaller: M) -> Self {
        RpcServer {
            marshaller,
            handlers: HashMap::new(),
            #[cfg(feature = "tokio")]
            async_handler_slots: Arc::new(tokio::sync::Semaphore::new(DEFAULT_ASYNC_HANDLER_LIMIT)),
        }
    }

    #[cfg(feature = "tokio")]
    pub fn with_async_handler_limit(marshaller: M, max_handlers: std::num::NonZeroUsize) -> Self {
        RpcServer {
            marshaller,
            handlers: HashMap::new(),
            async_handler_slots: Arc::new(tokio::sync::Semaphore::new(max_handlers.get())),
        }
    }

    pub fn handle_frame(&self, frame: &Frame) -> Result<Frame, ServerError>
    where
        M: WireCodec,
    {
        let request = decode_request(frame)?;
        if let Some(response) = codec_mismatch_response(&self.marshaller, &request) {
            return Ok(response);
        }

        let Some(handler) = self.handlers.get(request.method) else {
            let message = format!("method not found: {}", request.method);
            return Ok(encode_error_response(
                self.marshaller.flag(),
                request.seq,
                request.method,
                message.as_bytes(),
            ));
        };

        handler(&request)
    }

    pub fn serve_once<R: Relay>(&self, relay: &mut R) -> Result<(), ServerError>
    where
        M: WireCodec,
    {
        let request = relay.receive()?;
        let response = self.handle_frame(&request)?;
        relay.send(&response)?;
        Ok(())
    }

    #[cfg(feature = "tokio")]
    pub async fn serve_once_async<R>(&self, relay: &mut R) -> Result<(), ServerError>
    where
        M: WireCodec + Clone + Send + Sync + 'static,
        R: crate::relay::AsyncRelay,
    {
        let request = relay.receive().await?;
        let handler_permit = self
            .async_handler_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| ServerError::HandlerCapacityClosed)?;
        let server = self.clone();
        let response = tokio::task::spawn_blocking(move || {
            let _handler_permit = handler_permit;
            server.handle_frame(&request)
        })
        .await
        .map_err(ServerError::HandlerTask)??;
        relay.send(&response).await?;
        Ok(())
    }
}

impl<M> RpcServer<M>
where
    M: Clone + Send + Sync + 'static,
{
    pub fn register<A, Res, F>(&mut self, method: impl Into<String>, handler: F)
    where
        M: Unmarshal<A> + Marshal<Res> + WireCodec,
        A: 'static,
        Res: 'static,
        F: Fn(A) -> Res + Send + Sync + 'static,
    {
        let marshaller = self.marshaller.clone();
        self.handlers.insert(
            method.into(),
            Arc::new(move |request| invoke(&marshaller, request, &handler)),
        );
    }

    pub fn register_result<A, Res, E, F>(&mut self, method: impl Into<String>, handler: F)
    where
        M: Unmarshal<A> + Marshal<Res> + WireCodec,
        A: 'static,
        Res: 'static,
        E: ToString + 'static,
        F: Fn(A) -> Result<Res, E> + Send + Sync + 'static,
    {
        let marshaller = self.marshaller.clone();
        self.handlers.insert(
            method.into(),
            Arc::new(move |request| invoke_result(&marshaller, request, &handler)),
        );
    }

    pub fn register_service<S, A, Res, F>(
        &mut self,
        method: impl Into<String>,
        service: Arc<S>,
        handler: F,
    ) where
        M: Unmarshal<A> + Marshal<Res> + WireCodec,
        S: Send + Sync + 'static,
        A: 'static,
        Res: 'static,
        F: Fn(&S, A) -> Res + Send + Sync + 'static,
    {
        self.register(method, move |args| handler(service.as_ref(), args));
    }

    pub fn register_service_result<S, A, Res, E, F>(
        &mut self,
        method: impl Into<String>,
        service: Arc<S>,
        handler: F,
    ) where
        M: Unmarshal<A> + Marshal<Res> + WireCodec,
        S: Send + Sync + 'static,
        A: 'static,
        Res: 'static,
        E: ToString + 'static,
        F: Fn(&S, A) -> Result<Res, E> + Send + Sync + 'static,
    {
        self.register_result(method, move |args| handler(service.as_ref(), args));
    }
}

pub fn decode_request(frame: &Frame) -> Result<Request<'_>, ServerError> {
    if frame.options.len() != 2 {
        return Err(ServerError::Malformed(
            "expected seq and method length options",
        ));
    }

    let seq = frame.options[0];
    let method_len = frame.options[1] as usize;

    if method_len > frame.payload.len() {
        return Err(ServerError::Malformed(
            "method length exceeds payload length",
        ));
    }

    let method = std::str::from_utf8(&frame.payload[..method_len])?;
    let args = &frame.payload[method_len..];

    Ok(Request {
        args,
        seq,
        method,
        flags: frame.header.flags,
    })
}

pub fn encode_response(flags: Flags, seq: u32, method: &str, body: &[u8]) -> Frame {
    let mut payload = Vec::with_capacity(method.len() + body.len());
    payload.extend_from_slice(method.as_bytes());
    payload.extend_from_slice(body);
    let options = vec![seq, method.len() as u32];
    Frame::new(VERSION_1, flags, options, payload)
}

pub fn encode_error_response(flags: Flags, seq: u32, method: &str, body: &[u8]) -> Frame {
    encode_response(flags | Flags::ERROR, seq, method, body)
}

fn codec_mismatch_response<M: WireCodec>(marshaller: &M, request: &Request) -> Option<Frame> {
    let expected = marshaller.flag();
    let got = codec_flags(request.flags);

    if got == expected {
        return None;
    }

    let message = format!("codec mismatch: expected {expected:?}, got {got:?}");
    Some(encode_error_response(
        expected,
        request.seq,
        request.method,
        message.as_bytes(),
    ))
}

fn codec_error_response<M: WireCodec>(
    marshaller: &M,
    request: &Request,
    context: &str,
    err: CodecError,
) -> Frame {
    let message = format!("{context}: {err}");
    encode_error_response(
        marshaller.flag(),
        request.seq,
        request.method,
        message.as_bytes(),
    )
}

pub fn invoke<A, Res, M, F>(
    marshaller: &M,
    request: &Request,
    handler: &F,
) -> Result<Frame, ServerError>
where
    M: Unmarshal<A> + Marshal<Res> + WireCodec,
    F: Fn(A) -> Res + ?Sized,
{
    if let Some(response) = codec_mismatch_response(marshaller, request) {
        return Ok(response);
    }

    let args = match marshaller.unmarshal(request.args) {
        Ok(args) => args,
        Err(err) => {
            return Ok(codec_error_response(
                marshaller,
                request,
                "failed to decode request body",
                err,
            ));
        }
    };
    let res = handler(args);
    let response = match marshaller.marshal(&res) {
        Ok(response) => response,
        Err(err) => {
            return Ok(codec_error_response(
                marshaller,
                request,
                "failed to encode response body",
                err,
            ));
        }
    };

    Ok(encode_response(
        marshaller.flag(),
        request.seq,
        request.method,
        &response,
    ))
}

pub fn invoke_result<A, Res, E, M, F>(
    marshaller: &M,
    request: &Request,
    handler: &F,
) -> Result<Frame, ServerError>
where
    M: Unmarshal<A> + Marshal<Res> + WireCodec,
    E: ToString,
    F: Fn(A) -> Result<Res, E> + ?Sized,
{
    if let Some(response) = codec_mismatch_response(marshaller, request) {
        return Ok(response);
    }

    let args = match marshaller.unmarshal(request.args) {
        Ok(args) => args,
        Err(err) => {
            return Ok(codec_error_response(
                marshaller,
                request,
                "failed to decode request body",
                err,
            ));
        }
    };

    match handler(args) {
        Ok(res) => {
            let response = match marshaller.marshal(&res) {
                Ok(response) => response,
                Err(err) => {
                    return Ok(codec_error_response(
                        marshaller,
                        request,
                        "failed to encode response body",
                        err,
                    ));
                }
            };

            Ok(encode_response(
                marshaller.flag(),
                request.seq,
                request.method,
                &response,
            ))
        }
        Err(err) => Ok(encode_error_response(
            marshaller.flag(),
            request.seq,
            request.method,
            err.to_string().as_bytes(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};

    use crate::codec::{Codec, GobCodec, ProtoCodec, RawCodec, WireCodec};
    use crate::relay::StreamRelay;

    use super::*;
    use rstest::rstest;
    use std::io::Cursor;
    #[cfg(feature = "tokio")]
    use std::sync::atomic::AtomicUsize;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn request_frame(seq: u32, method: &str, flags: Flags, args: &[u8]) -> Frame {
        let mut payload = method.as_bytes().to_vec();
        payload.extend_from_slice(args);
        Frame::new(VERSION_1, flags, vec![seq, method.len() as u32], payload)
    }

    #[test]
    fn it_succeeds_decoding_request() {
        let seq = 1;
        let flags = Codec::Json.flag();
        let frame = request_frame(seq, "App.Hi", flags, &[]);

        let result = decode_request(&frame).unwrap();
        assert_eq!(result.seq, seq);
        assert_eq!(result.flags, flags);
        assert_eq!(result.method, "App.Hi");
        assert!(result.args.is_empty());
    }

    #[test]
    fn it_fails_on_invalid_size() {
        let frame = Frame::new(VERSION_1, Codec::Json.flag(), vec![1], b"App.Hi".to_vec());

        let result = decode_request(&frame);
        assert!(matches!(result.unwrap_err(), ServerError::Malformed(_)));
    }

    #[test]
    fn it_fails_on_invalid_method_length() {
        let frame = Frame::new(
            VERSION_1,
            Codec::Json.flag(),
            vec![1, 7],
            b"App.Hi".to_vec(),
        );

        let result = decode_request(&frame);
        assert!(matches!(result.unwrap_err(), ServerError::Malformed(_)));
    }

    #[test]
    fn it_fails_on_invalid_utf8_conversion() {
        let frame = Frame::new(
            VERSION_1,
            Codec::Json.flag(),
            vec![1, 4],
            vec![0, 159, 146, 150],
        );

        let result = decode_request(&frame);
        assert!(matches!(result.unwrap_err(), ServerError::MethodName(_)));
    }

    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Greeting {
        #[serde(rename = "Name")]
        name: String,
    }

    #[derive(Clone, PartialEq, prost::Message)]
    struct ProtoGreeting {
        #[prost(string, tag = "1")]
        name: String,
    }

    #[test]
    fn it_succeeds_invoking() {
        let marshaller = Codec::Json;

        let message = Greeting {
            name: "Anthony".into(),
        };
        let args = marshaller.marshal(&message).unwrap();

        let request = Request {
            seq: 1,
            method: "App.Hi",
            args: &args,
            flags: marshaller.flag(),
        };

        let handler = |g: Greeting| Greeting {
            name: format!("Hi {}", g.name),
        };

        let frame = invoke(&marshaller, &request, &handler).unwrap();
        assert_eq!(frame.options, vec![1, "App.Hi".len() as u32]);
        assert!(frame.payload.starts_with(b"App.Hi"));

        let body = &frame.payload["App.Hi".len()..];
        let decoded: Greeting = marshaller.unmarshal(body).unwrap();

        assert_eq!(decoded, handler(message));
    }

    #[test]
    fn it_succeeds_invoking_result_handler() {
        let marshaller = Codec::Json;

        let message = Greeting {
            name: "Anthony".into(),
        };
        let args = marshaller.marshal(&message).unwrap();

        let request = Request {
            seq: 1,
            method: "App.Hi",
            args: &args,
            flags: marshaller.flag(),
        };

        let handler = |g: Greeting| -> Result<Greeting, String> {
            Ok(Greeting {
                name: format!("Hi {}", g.name),
            })
        };

        let frame = invoke_result(&marshaller, &request, &handler).unwrap();
        let body = &frame.payload["App.Hi".len()..];
        let decoded: Greeting = marshaller.unmarshal(body).unwrap();

        assert_eq!(decoded.name, "Hi Anthony");
    }

    #[test]
    fn it_encodes_result_handler_error_as_error_frame() {
        let marshaller = Codec::Json;
        let message = Greeting {
            name: "Anthony".into(),
        };
        let args = marshaller.marshal(&message).unwrap();

        let request = Request {
            seq: 1,
            method: "App.Hi",
            args: &args,
            flags: marshaller.flag(),
        };

        let handler =
            |_g: Greeting| -> Result<Greeting, String> { Err("customer is blocked".to_string()) };

        let frame = invoke_result(&marshaller, &request, &handler).unwrap();

        assert!(frame.header.flags.contains(Flags::ERROR));
        assert_eq!(&frame.payload["App.Hi".len()..], b"customer is blocked");
    }

    #[test]
    fn it_encodes_request_decode_failure_as_error_frame() {
        let marshaller = Codec::Json;
        let mut server = RpcServer::new(marshaller);
        server.register("App.Hi", |g: Greeting| g);

        let response = server
            .handle_frame(&request_frame(
                17,
                "App.Hi",
                marshaller.flag(),
                br#""not a greeting""#,
            ))
            .unwrap();

        assert_eq!(response.options, vec![17, "App.Hi".len() as u32]);
        assert_eq!(codec_flags(response.header.flags), marshaller.flag());
        assert!(response.header.flags.contains(Flags::ERROR));
        assert!(
            String::from_utf8_lossy(&response.payload["App.Hi".len()..])
                .contains("failed to decode request body")
        );
    }

    #[derive(Clone, Copy)]
    struct FailingMarshalCodec;

    impl WireCodec for FailingMarshalCodec {
        fn flag(&self) -> Flags {
            Flags::CODEC_JSON
        }
    }

    impl Unmarshal<Greeting> for FailingMarshalCodec {
        fn unmarshal(&self, bytes: &[u8]) -> Result<Greeting, CodecError> {
            Codec::Json.unmarshal(bytes)
        }
    }

    impl Marshal<Greeting> for FailingMarshalCodec {
        fn marshal(&self, _value: &Greeting) -> Result<Vec<u8>, CodecError> {
            Err(CodecError::RawExpected)
        }
    }

    #[test]
    fn it_encodes_response_marshal_failure_as_error_frame() {
        let marshaller = FailingMarshalCodec;
        let mut server = RpcServer::new(marshaller);
        server.register("App.Hi", |g: Greeting| g);
        let args = Codec::Json
            .marshal(&Greeting {
                name: "Anthony".into(),
            })
            .unwrap();

        let response = server
            .handle_frame(&request_frame(18, "App.Hi", marshaller.flag(), &args))
            .unwrap();

        assert_eq!(response.options, vec![18, "App.Hi".len() as u32]);
        assert!(response.header.flags.contains(Flags::ERROR));
        assert!(
            String::from_utf8_lossy(&response.payload["App.Hi".len()..])
                .contains("failed to encode response body")
        );
    }

    #[test]
    fn it_rejects_requests_encoded_with_another_codec() {
        let marshaller = Codec::Json;
        let called = Arc::new(AtomicBool::new(false));
        let called_by_handler = called.clone();
        let mut server = RpcServer::new(marshaller);
        server.register("App.Number", move |value: u8| {
            called_by_handler.store(true, Ordering::SeqCst);
            value
        });

        let response = server
            .handle_frame(&request_frame(
                19,
                "App.Number",
                Flags::CODEC_MSGPACK,
                &[0x31],
            ))
            .unwrap();

        assert!(!called.load(Ordering::SeqCst));
        assert_eq!(codec_flags(response.header.flags), marshaller.flag());
        assert!(response.header.flags.contains(Flags::ERROR));
        assert!(
            String::from_utf8_lossy(&response.payload["App.Number".len()..])
                .contains("codec mismatch")
        );
    }

    #[test]
    fn it_rejects_mismatched_codec_before_method_lookup() {
        let marshaller = Codec::Json;
        let server = RpcServer::new(marshaller);

        let response = server
            .handle_frame(&request_frame(20, "App.Missing", Flags::CODEC_MSGPACK, &[]))
            .unwrap();

        assert_eq!(codec_flags(response.header.flags), marshaller.flag());
        assert!(response.header.flags.contains(Flags::ERROR));
        let body = String::from_utf8_lossy(&response.payload["App.Missing".len()..]);
        assert!(body.contains("codec mismatch"));
        assert!(!body.contains("method not found"));
    }

    #[test]
    fn it_registers_service_methods() {
        struct GreetingService;

        impl GreetingService {
            fn hi(&self, g: Greeting) -> Greeting {
                Greeting {
                    name: format!("Hi {}", g.name),
                }
            }

            fn fail(&self, _g: Greeting) -> Result<Greeting, String> {
                Err("customer is blocked".to_string())
            }
        }

        let greetings = Arc::new(GreetingService);
        let marshaller = Codec::Json;
        let mut server = RpcServer::new(marshaller);

        server.register_service("App.Hi", greetings.clone(), GreetingService::hi);
        server.register_service_result("App.Fail", greetings, GreetingService::fail);

        let message = Greeting {
            name: "Anthony".into(),
        };
        let args = marshaller.marshal(&message).unwrap();

        let response = server
            .handle_frame(&request_frame(1, "App.Hi", marshaller.flag(), &args))
            .unwrap();
        let body = &response.payload["App.Hi".len()..];
        let decoded: Greeting = marshaller.unmarshal(body).unwrap();
        assert_eq!(decoded.name, "Hi Anthony");

        let response = server
            .handle_frame(&request_frame(2, "App.Fail", marshaller.flag(), &args))
            .unwrap();

        assert!(response.header.flags.contains(Flags::ERROR));
        assert_eq!(
            &response.payload["App.Fail".len()..],
            b"customer is blocked"
        );
    }

    #[rstest]
    #[case::json(Codec::Json)]
    #[case::msgpack(Codec::MsgPack)]
    fn it_serves_codec_handlers(#[case] marshaller: Codec) {
        let mut server = RpcServer::new(marshaller);
        server.register("App.Hi", |g: Greeting| Greeting {
            name: format!("Hi {}", g.name),
        });

        let message = Greeting {
            name: "Anthony".into(),
        };
        let args = marshaller.marshal(&message).unwrap();

        let response = server
            .handle_frame(&request_frame(1, "App.Hi", marshaller.flag(), &args))
            .unwrap();

        assert_eq!(response.options, vec![1, "App.Hi".len() as u32]);
        assert!(response.header.flags.contains(marshaller.flag()));

        let body = &response.payload["App.Hi".len()..];
        let decoded: Greeting = marshaller.unmarshal(body).unwrap();
        assert_eq!(decoded.name, "Hi Anthony");
    }

    #[test]
    fn it_serves_proto_handlers() {
        let marshaller = ProtoCodec;
        let mut server = RpcServer::new(marshaller);
        server.register("App.Hi", |g: ProtoGreeting| ProtoGreeting {
            name: format!("Hi {}", g.name),
        });

        let message = ProtoGreeting {
            name: "Anthony".into(),
        };
        let args = marshaller.marshal(&message).unwrap();

        let response = server
            .handle_frame(&request_frame(1, "App.Hi", marshaller.flag(), &args))
            .unwrap();

        assert_eq!(response.options, vec![1, "App.Hi".len() as u32]);
        assert!(response.header.flags.contains(marshaller.flag()));

        let body = &response.payload["App.Hi".len()..];
        let decoded: ProtoGreeting = marshaller.unmarshal(body).unwrap();
        assert_eq!(decoded.name, "Hi Anthony");
    }

    #[test]
    fn it_serves_raw_handlers() {
        let marshaller = RawCodec;
        let mut server = RpcServer::new(marshaller);
        server.register("App.Raw", |mut data: Vec<u8>| {
            data.extend_from_slice(b"!");
            data
        });

        let message = b"Anthony".to_vec();
        let args = marshaller.marshal(&message).unwrap();

        let response = server
            .handle_frame(&request_frame(1, "App.Raw", marshaller.flag(), &args))
            .unwrap();

        assert_eq!(response.options, vec![1, "App.Raw".len() as u32]);
        assert!(response.header.flags.contains(marshaller.flag()));
        assert_eq!(&response.payload["App.Raw".len()..], b"Anthony!");
    }

    #[test]
    fn it_returns_an_error_frame_when_gob_is_requested() {
        let marshaller = GobCodec;
        let called = Arc::new(AtomicBool::new(false));
        let called_by_handler = called.clone();
        let mut server = RpcServer::new(marshaller);
        server.register("App.Number", move |value: u8| {
            called_by_handler.store(true, Ordering::SeqCst);
            value
        });

        let response = server
            .handle_frame(&request_frame(
                1,
                "App.Number",
                marshaller.flag(),
                &[3, 6, 0, 1],
            ))
            .unwrap();

        assert!(!called.load(Ordering::SeqCst));
        assert!(response.header.flags.contains(Flags::ERROR));
        assert!(
            String::from_utf8_lossy(&response.payload["App.Number".len()..])
                .contains("Gob encoding and decoding are unavailable")
        );
    }

    #[test]
    fn it_succeeds_invoking_raw() {
        let marshaller = RawCodec;
        let message = b"Anthony".to_vec();
        let request = Request {
            seq: 1,
            method: "App.Raw",
            args: &message,
            flags: marshaller.flag(),
        };

        let handler = |mut data: Vec<u8>| {
            data.extend_from_slice(b"!");
            data
        };

        let frame = invoke(&marshaller, &request, &handler).unwrap();

        assert_eq!(&frame.payload["App.Raw".len()..], b"Anthony!");
    }

    #[test]
    fn it_rejects_invoking_gob() {
        let marshaller = GobCodec;
        let request = Request {
            seq: 1,
            method: "App.Number",
            args: &[3, 6, 0, 1],
            flags: marshaller.flag(),
        };

        let handler = |value: u8| value;
        let frame = invoke(&marshaller, &request, &handler).unwrap();

        assert!(frame.header.flags.contains(Flags::ERROR));
        assert!(
            String::from_utf8_lossy(&frame.payload["App.Number".len()..])
                .contains("Gob encoding and decoding are unavailable")
        );
    }

    #[test]
    fn it_returns_error_frame_for_missing_method() {
        let marshaller = Codec::Json;
        let server = RpcServer::new(marshaller);
        let request = request_frame(7, "App.Missing", marshaller.flag(), &[]);

        let frame = server.handle_frame(&request).unwrap();

        assert!(frame.header.flags.contains(Flags::ERROR));
        assert_eq!(frame.options, vec![7, "App.Missing".len() as u32]);
        assert!(frame.payload.ends_with(b"method not found: App.Missing"));
    }

    #[test]
    fn it_serves_one_frame_over_relay() {
        let marshaller = Codec::Json;
        let mut server = RpcServer::new(marshaller);
        server.register("App.Hi", |g: Greeting| Greeting {
            name: format!("Hi {}", g.name),
        });

        let message = Greeting {
            name: "Anthony".into(),
        };
        let args = marshaller.marshal(&message).unwrap();
        let request = request_frame(1, "App.Hi", marshaller.flag(), &args);
        let mut relay = StreamRelay::new(Cursor::new(request.to_bytes()));

        server.serve_once(&mut relay).unwrap();

        let mut cursor = relay.into_inner().unwrap();
        cursor.set_position(request.to_bytes().len() as u64);
        let response = crate::frame::read_frame(&mut cursor).unwrap();
        assert_eq!(response.options, vec![1, "App.Hi".len() as u32]);
        assert!(response.payload.starts_with(b"App.Hi"));
    }

    #[cfg(feature = "tokio")]
    #[tokio::test]
    async fn it_serves_one_frame_over_async_relay() {
        use crate::relay::AsyncSocketRelay;
        use tokio::io::AsyncWriteExt;

        let marshaller = Codec::Json;
        let mut server = RpcServer::new(marshaller);
        server.register("App.Hi", |g: Greeting| Greeting {
            name: format!("Hi {}", g.name),
        });

        let message = Greeting {
            name: "Anthony".into(),
        };
        let args = marshaller.marshal(&message).unwrap();
        let request = request_frame(1, "App.Hi", marshaller.flag(), &args);
        let (mut client, server_stream) = tokio::io::duplex(4096);
        let mut relay = AsyncSocketRelay::new(server_stream);

        client.write_all(&request.to_bytes()).await.unwrap();
        client.flush().await.unwrap();

        server.serve_once_async(&mut relay).await.unwrap();

        let response = crate::frame::read_frame_async(&mut client).await.unwrap();
        assert_eq!(response.options, vec![1, "App.Hi".len() as u32]);
        assert!(response.payload.starts_with(b"App.Hi"));
    }

    #[cfg(feature = "tokio")]
    #[tokio::test]
    async fn async_serving_does_not_block_the_executor_thread() {
        use crate::relay::AsyncSocketRelay;
        use tokio::io::AsyncWriteExt;

        let marshaller = Codec::Json;
        let mut server = RpcServer::new(marshaller);
        server.register("App.Slow", |g: Greeting| {
            std::thread::sleep(std::time::Duration::from_millis(200));
            g
        });

        let args = marshaller
            .marshal(&Greeting {
                name: "Anthony".into(),
            })
            .unwrap();
        let request = request_frame(1, "App.Slow", marshaller.flag(), &args);
        let (mut client, server_stream) = tokio::io::duplex(4096);
        let mut relay = AsyncSocketRelay::new(server_stream);
        client.write_all(&request.to_bytes()).await.unwrap();

        let started = std::time::Instant::now();
        let result = tokio::time::timeout(
            std::time::Duration::from_millis(30),
            server.serve_once_async(&mut relay),
        )
        .await;

        assert!(result.is_err());
        assert!(started.elapsed() < std::time::Duration::from_millis(150));
    }

    #[cfg(feature = "tokio")]
    #[tokio::test]
    async fn cancelled_async_handlers_remain_capacity_bounded() {
        use crate::relay::AsyncSocketRelay;
        use std::num::NonZeroUsize;
        use tokio::io::AsyncWriteExt;

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_by_handler = calls.clone();
        let marshaller = Codec::Json;
        let mut server =
            RpcServer::with_async_handler_limit(marshaller, NonZeroUsize::new(1).unwrap());
        server.register("App.Slow", move |g: Greeting| {
            calls_by_handler.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(200));
            g
        });
        let server = Arc::new(server);

        let args = marshaller
            .marshal(&Greeting {
                name: "Anthony".into(),
            })
            .unwrap();
        let request = request_frame(1, "App.Slow", marshaller.flag(), &args).to_bytes();

        let (mut first_client, first_stream) = tokio::io::duplex(4096);
        first_client.write_all(&request).await.unwrap();
        let first_server = server.clone();
        let first_task = tokio::spawn(async move {
            let mut relay = AsyncSocketRelay::new(first_stream);
            tokio::time::timeout(
                std::time::Duration::from_millis(30),
                first_server.serve_once_async(&mut relay),
            )
            .await
        });

        tokio::time::timeout(std::time::Duration::from_millis(50), async {
            while calls.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("first handler should start");
        assert!(first_task.await.unwrap().is_err());

        let (mut second_client, second_stream) = tokio::io::duplex(4096);
        second_client.write_all(&request).await.unwrap();
        let second_server = server.clone();
        let second_task = tokio::spawn(async move {
            let mut relay = AsyncSocketRelay::new(second_stream);
            tokio::time::timeout(
                std::time::Duration::from_millis(30),
                second_server.serve_once_async(&mut relay),
            )
            .await
        });

        assert!(second_task.await.unwrap().is_err());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(server.async_handler_slots.available_permits(), 0);

        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert_eq!(server.async_handler_slots.available_permits(), 1);
    }
}
