use crate::codec::{CodecError, Marshal, Unmarshal, WireCodec, codec_flags};
use crate::frame::{Flags, Frame, FrameError, VERSION_1};
use crate::relay::Relay;
use std::str::Utf8Error;

fn encode_request(flag: Flags, seq: u64, method: &str, body: &[u8]) -> Result<Frame, RpcError> {
    let seq = u32::try_from(seq).map_err(|_| RpcError::SequenceTooLarge(seq))?;
    let method_len =
        u32::try_from(method.len()).map_err(|_| RpcError::MethodNameTooLarge(method.len()))?;

    let mut payload = Vec::with_capacity(method.len() + body.len());
    payload.extend_from_slice(method.as_bytes());
    payload.extend_from_slice(body);
    let options = vec![seq, method_len];

    Ok(Frame::new(VERSION_1, flag, options, payload))
}

fn split_rpc_payload(frame: &Frame) -> Result<(u32, &str, &[u8]), RpcError> {
    if frame.options.len() != 2 {
        return Err(RpcError::Malformed(
            "expected seq and method length options",
        ));
    }

    let seq = frame.options[0];
    let method_len = frame.options[1] as usize;
    if method_len > frame.payload.len() {
        return Err(RpcError::Malformed("method length exceeds payload length"));
    }

    let method = std::str::from_utf8(&frame.payload[..method_len])?;
    let body = &frame.payload[method_len..];
    Ok((seq, method, body))
}

fn decode_response<T, M>(marshaller: &M, frame: &Frame, expected_seq: u64) -> Result<T, RpcError>
where
    M: Unmarshal<T> + WireCodec,
{
    let (seq, _, body) = split_rpc_payload(frame)?;
    if u64::from(seq) != expected_seq {
        return Err(RpcError::UnexpectedSequence {
            expected: expected_seq,
            got: u64::from(seq),
        });
    }

    if frame.header.flags.contains(Flags::ERROR) {
        return Err(RpcError::Remote(String::from_utf8_lossy(body).into_owned()));
    }

    if codec_flags(frame.header.flags) != marshaller.flag() {
        return Err(RpcError::CodecMismatch {
            expected: marshaller.flag(),
            got: frame.header.flags,
        });
    }

    let value = marshaller.unmarshal(body)?;
    Ok(value)
}

#[derive(Debug)]
pub enum RpcError {
    Remote(String),
    Codec(CodecError),
    Frame(FrameError),
    CodecMismatch { expected: Flags, got: Flags },
    Malformed(&'static str),
    MethodName(Utf8Error),
    MethodNameTooLarge(usize),
    SequenceTooLarge(u64),
    UnexpectedSequence { expected: u64, got: u64 },
}

impl From<CodecError> for RpcError {
    fn from(err: CodecError) -> Self {
        RpcError::Codec(err)
    }
}

impl From<FrameError> for RpcError {
    fn from(err: FrameError) -> Self {
        RpcError::Frame(err)
    }
}

impl From<Utf8Error> for RpcError {
    fn from(err: Utf8Error) -> Self {
        RpcError::MethodName(err)
    }
}

pub struct RpcClient<R, M> {
    relay: R,
    seq: u64,
    marshaller: M,
}

impl<R: Relay, M> RpcClient<R, M> {
    pub fn new(relay: R, marshaller: M) -> Self {
        RpcClient {
            relay,
            seq: 0,
            marshaller,
        }
    }

    pub fn call<A, Res>(&mut self, method: &str, args: &A) -> Result<Res, RpcError>
    where
        M: Marshal<A> + Unmarshal<Res> + WireCodec,
    {
        self.seq += 1;
        let body = self.marshaller.marshal(args)?;
        let request = encode_request(self.marshaller.flag(), self.seq, method, &body)?;

        self.relay.send(&request)?;
        let response = self.relay.receive()?;

        decode_response(&self.marshaller, &response, self.seq)
    }

    pub fn close(&mut self) -> Result<(), RpcError> {
        self.relay.close()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::{Codec, GobCodec, ProtoCodec, RawCodec};
    use crate::frame::{Flags, Frame, build_frame, parse_frame};
    use crate::relay::Relay;
    use rstest::rstest;
    use serde::{Deserialize, Serialize};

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

    fn response_frame(seq: u32, method: &str, flags: Flags, body: &[u8]) -> Frame {
        let mut payload = method.as_bytes().to_vec();
        payload.extend_from_slice(body);
        Frame::new(VERSION_1, flags, vec![seq, method.len() as u32], payload)
    }

    #[test]
    fn it_succeeds_encoding_request() {
        let seq = 1;
        let method = "App.Hi";
        let body = b"Antony";
        let frame = encode_request(Flags::CODEC_JSON, seq, method, body).unwrap();

        assert_eq!(frame.header.version, VERSION_1);
        assert!(frame.header.flags.contains(Flags::CODEC_JSON));
        assert_eq!(
            frame.header.payload_length,
            (method.len() + body.len()) as u32
        );
        assert_eq!(frame.payload, [method.as_bytes(), body].concat());
        assert_eq!(frame.options, [seq as u32, method.len() as u32].to_vec());
    }

    #[test]
    fn it_succeeds_decoding_response() {
        let greeting = Greeting {
            name: "Antony".into(),
        };
        let codec = Codec::Json;

        let payload = codec.marshal(&greeting).unwrap();

        let encoded = response_frame(1, "App.Hi", Flags::CODEC_JSON, &payload).to_bytes();
        let parsed = parse_frame(&encoded).unwrap();
        let decoded = decode_response::<Greeting, Codec>(&Codec::Json, &parsed, 1).unwrap();
        assert_eq!(decoded, greeting);
    }

    #[test]
    fn it_succeeds_decoding_error_response() {
        let codec = Codec::Json;

        let error_message = "Something went wrong";
        let frame = response_frame(
            1,
            "App.Hi",
            Flags::CODEC_JSON | Flags::ERROR,
            error_message.as_bytes(),
        );

        let result: Result<Greeting, RpcError> =
            decode_response::<Greeting, Codec>(&codec, &frame, 1);

        assert!(matches!(result.unwrap_err(), RpcError::Remote(ref msg) if msg == error_message));
    }

    #[test]
    fn it_fails_on_decode_of_mismatched_flags() {
        let greeting = Greeting {
            name: "Antony".into(),
        };
        let codec = Codec::Json;

        let payload = codec.marshal(&greeting).unwrap();

        let encoded = response_frame(1, "App.Hi", Flags::CODEC_MSGPACK, &payload).to_bytes();
        let parsed = parse_frame(&encoded).unwrap();
        let result = decode_response::<Greeting, Codec>(&Codec::Json, &parsed, 1);

        assert!(matches!(
            result.unwrap_err(),
            RpcError::CodecMismatch {
                expected: Flags::CODEC_JSON,
                got: Flags::CODEC_MSGPACK
            }
        ));
    }

    #[test]
    fn it_fails_on_decode_of_ambiguous_codec_flags() {
        let greeting = Greeting {
            name: "Antony".into(),
        };
        let codec = Codec::Json;
        let payload = codec.marshal(&greeting).unwrap();
        let frame = response_frame(
            1,
            "App.Hi",
            Flags::CODEC_JSON | Flags::CODEC_MSGPACK,
            &payload,
        );

        let result = decode_response::<Greeting, Codec>(&codec, &frame, 1);

        assert!(matches!(
            result.unwrap_err(),
            RpcError::CodecMismatch {
                expected: Flags::CODEC_JSON,
                got
            } if got == (Flags::CODEC_JSON | Flags::CODEC_MSGPACK)
        ));
    }

    #[test]
    fn it_fails_on_unexpected_sequence() {
        let greeting = Greeting {
            name: "Antony".into(),
        };
        let codec = Codec::Json;
        let payload = codec.marshal(&greeting).unwrap();
        let frame = response_frame(2, "App.Hi", Flags::CODEC_JSON, &payload);

        let result = decode_response::<Greeting, Codec>(&codec, &frame, 1);

        assert!(matches!(
            result.unwrap_err(),
            RpcError::UnexpectedSequence {
                expected: 1,
                got: 2
            }
        ));
    }

    struct MockRelay {
        payload: Vec<u8>,
        flag: Flags,
        sent: Option<Frame>,
    }

    impl Relay for MockRelay {
        fn send(&mut self, frame: &Frame) -> Result<(), FrameError> {
            self.sent = Some(frame.clone());
            Ok(())
        }

        fn receive(&mut self) -> Result<Frame, FrameError> {
            let request = self.sent.as_ref().unwrap();
            let method_len = request.options[1] as usize;
            let method = std::str::from_utf8(&request.payload[..method_len]).unwrap();
            Ok(response_frame(
                request.options[0],
                method,
                self.flag,
                &self.payload,
            ))
        }

        fn close(&mut self) -> Result<(), FrameError> {
            Ok(())
        }
    }

    #[rstest]
    #[case::json(Codec::Json)]
    #[case::msgpack(Codec::MsgPack)]
    fn it_succeeds_relaying(#[case] marshaller: Codec) {
        let message = Greeting {
            name: "Antony".into(),
        };
        let payload = marshaller.marshal(&message).unwrap();
        let relay = MockRelay {
            payload,
            flag: marshaller.flag(),
            sent: None,
        };

        let mut client = RpcClient::new(relay, marshaller);
        let result: Greeting = client.call("App.Hi", &"Antony").unwrap();

        assert_eq!(result, message);
    }

    #[test]
    fn it_succeeds_relaying_proto() {
        let marshaller = ProtoCodec;

        let message = ProtoGreeting {
            name: "Antony".into(),
        };
        let payload = marshaller.marshal(&message).unwrap();
        let relay = MockRelay {
            payload,
            flag: marshaller.flag(),
            sent: None,
        };

        let mut client = RpcClient::new(relay, marshaller);
        let result: ProtoGreeting = client.call("App.Hi", &message).unwrap();

        assert_eq!(message, result);
    }

    #[test]
    fn it_succeeds_relaying_raw() {
        let marshaller = RawCodec;
        let message = b"Antony".to_vec();
        let relay = MockRelay {
            payload: message.clone(),
            flag: marshaller.flag(),
            sent: None,
        };

        let mut client = RpcClient::new(relay, marshaller);
        let result: Vec<u8> = client.call("App.Hi", &message).unwrap();

        assert_eq!(message, result);
    }

    #[test]
    fn it_reports_gob_as_unavailable_before_relaying() {
        let marshaller = GobCodec;
        let message = Greeting {
            name: "Antony".into(),
        };
        let relay = MockRelay {
            payload: Vec::new(),
            flag: marshaller.flag(),
            sent: None,
        };

        let mut client = RpcClient::new(relay, marshaller);
        let result: Result<Greeting, RpcError> = client.call("App.Hi", &message);

        assert!(matches!(
            result,
            Err(RpcError::Codec(CodecError::GobDecoderUnavailable))
        ));
    }

    #[test]
    fn request_bytes_match_upstream_envelope_shape() {
        let frame = encode_request(Flags::CODEC_RAW, 7, "App.Hi", b"abc").unwrap();
        let encoded = build_frame(
            VERSION_1,
            Flags::CODEC_RAW,
            b"App.Hiabc",
            &[7, "App.Hi".len() as u32],
        );

        assert_eq!(frame.to_bytes(), encoded);
    }
}
