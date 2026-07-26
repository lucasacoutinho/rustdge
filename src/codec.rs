use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt;
use std::io::Cursor;

use crate::frame::Flags;

pub trait WireCodec {
    fn flag(&self) -> Flags;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecKind {
    Raw,
    Json,
    MsgPack,
    Gob,
    Proto,
}

impl CodecKind {
    pub fn from_flags(flags: Flags) -> Option<Self> {
        match codec_flags(flags) {
            Flags::CODEC_RAW => Some(CodecKind::Raw),
            Flags::CODEC_JSON => Some(CodecKind::Json),
            Flags::CODEC_MSGPACK => Some(CodecKind::MsgPack),
            Flags::CODEC_GOB => Some(CodecKind::Gob),
            Flags::CODEC_PROTO => Some(CodecKind::Proto),
            _ => None,
        }
    }
}

pub(crate) fn codec_flags(flags: Flags) -> Flags {
    flags
        & (Flags::CODEC_RAW
            | Flags::CODEC_JSON
            | Flags::CODEC_MSGPACK
            | Flags::CODEC_GOB
            | Flags::CODEC_PROTO)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Json,
    MsgPack,
}

impl Codec {
    pub fn from_flags(flags: Flags) -> Option<Codec> {
        match CodecKind::from_flags(flags) {
            Some(CodecKind::Json) => Some(Codec::Json),
            Some(CodecKind::MsgPack) => Some(Codec::MsgPack),
            _ => None,
        }
    }
}

impl WireCodec for Codec {
    fn flag(&self) -> Flags {
        match self {
            Codec::Json => Flags::CODEC_JSON,
            Codec::MsgPack => Flags::CODEC_MSGPACK,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtoCodec;

impl WireCodec for ProtoCodec {
    fn flag(&self) -> Flags {
        Flags::CODEC_PROTO
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawCodec;

impl WireCodec for RawCodec {
    fn flag(&self) -> Flags {
        Flags::CODEC_RAW
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GobCodec;

impl WireCodec for GobCodec {
    fn flag(&self) -> Flags {
        Flags::CODEC_GOB
    }
}

#[derive(Debug)]
pub enum CodecError {
    Json(serde_json::Error),
    MsgPackEncode(rmp_serde::encode::Error),
    MsgPackDecode(rmp_serde::decode::Error),
    Proto(prost::DecodeError),
    TrailingData(&'static str),
    GobMalformed(&'static str),
    GobDecoderUnavailable,
    GobEmpty,
    RawExpected,
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodecError::Json(err) => write!(f, "JSON codec error: {err}"),
            CodecError::MsgPackEncode(err) => write!(f, "MessagePack encode error: {err}"),
            CodecError::MsgPackDecode(err) => write!(f, "MessagePack decode error: {err}"),
            CodecError::Proto(err) => write!(f, "Protobuf codec error: {err}"),
            CodecError::TrailingData(codec) => {
                write!(f, "{codec} codec received trailing top-level data")
            }
            CodecError::GobMalformed(reason) => write!(f, "malformed Gob stream: {reason}"),
            CodecError::GobDecoderUnavailable => {
                write!(
                    f,
                    "Gob encoding and decoding are unavailable until a panic-safe implementation is available"
                )
            }
            CodecError::GobEmpty => write!(f, "Gob codec received an empty stream"),
            CodecError::RawExpected => write!(f, "raw codec expected a byte buffer"),
        }
    }
}

impl From<serde_json::Error> for CodecError {
    fn from(err: serde_json::Error) -> Self {
        CodecError::Json(err)
    }
}

impl From<rmp_serde::encode::Error> for CodecError {
    fn from(err: rmp_serde::encode::Error) -> Self {
        CodecError::MsgPackEncode(err)
    }
}

impl From<rmp_serde::decode::Error> for CodecError {
    fn from(err: rmp_serde::decode::Error) -> Self {
        CodecError::MsgPackDecode(err)
    }
}

impl From<prost::DecodeError> for CodecError {
    fn from(err: prost::DecodeError) -> Self {
        CodecError::Proto(err)
    }
}

pub trait Marshal<T> {
    fn marshal(&self, value: &T) -> Result<Vec<u8>, CodecError>;
}

impl<T: Serialize> Marshal<T> for Codec {
    fn marshal(&self, value: &T) -> Result<Vec<u8>, CodecError> {
        match self {
            Codec::Json => Ok(serde_json::to_vec(value)?),
            Codec::MsgPack => {
                let mut buffer = Vec::new();
                value.serialize(&mut rmp_serde::Serializer::new(&mut buffer).with_struct_map())?;
                Ok(buffer)
            }
        }
    }
}

impl<T: prost::Message> Marshal<T> for ProtoCodec {
    fn marshal(&self, value: &T) -> Result<Vec<u8>, CodecError> {
        Ok(value.encode_to_vec())
    }
}

impl Marshal<Vec<u8>> for RawCodec {
    fn marshal(&self, value: &Vec<u8>) -> Result<Vec<u8>, CodecError> {
        Ok(value.clone())
    }
}

impl<T> Marshal<T> for GobCodec {
    fn marshal(&self, _value: &T) -> Result<Vec<u8>, CodecError> {
        Err(CodecError::GobDecoderUnavailable)
    }
}

pub trait Unmarshal<T> {
    fn unmarshal(&self, bytes: &[u8]) -> Result<T, CodecError>;
}

impl<T: DeserializeOwned> Unmarshal<T> for Codec {
    fn unmarshal(&self, bytes: &[u8]) -> Result<T, CodecError> {
        match self {
            Codec::Json => Ok(serde_json::from_slice(bytes)?),
            Codec::MsgPack => {
                let mut decoder = rmp_serde::Deserializer::new(Cursor::new(bytes));
                let value = serde::Deserialize::deserialize(&mut decoder)?;
                let input_len = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
                if decoder.position() != input_len {
                    return Err(CodecError::TrailingData("MessagePack"));
                }
                Ok(value)
            }
        }
    }
}

impl<T: prost::Message + Default> Unmarshal<T> for ProtoCodec {
    fn unmarshal(&self, bytes: &[u8]) -> Result<T, CodecError> {
        Ok(T::decode(bytes)?)
    }
}

impl Unmarshal<Vec<u8>> for RawCodec {
    fn unmarshal(&self, bytes: &[u8]) -> Result<Vec<u8>, CodecError> {
        Ok(bytes.to_vec())
    }
}

impl<T> Unmarshal<T> for GobCodec {
    fn unmarshal(&self, bytes: &[u8]) -> Result<T, CodecError> {
        validate_gob_stream(bytes)?;
        Err(CodecError::GobDecoderUnavailable)
    }
}

fn validate_gob_stream(bytes: &[u8]) -> Result<(), CodecError> {
    if bytes.is_empty() {
        return Err(CodecError::GobEmpty);
    }

    let mut offset = 0;
    let mut saw_value = false;
    while offset < bytes.len() {
        if saw_value {
            return Err(CodecError::TrailingData("Gob"));
        }

        let (section_length, prefix_length) = read_gob_uint(&bytes[offset..])
            .ok_or(CodecError::GobMalformed("invalid section length"))?;
        let section_length = usize::try_from(section_length)
            .map_err(|_| CodecError::GobMalformed("section length exceeds platform limits"))?;
        if section_length == 0 {
            return Err(CodecError::GobMalformed("section has no type identifier"));
        }

        let section_start = offset
            .checked_add(prefix_length)
            .ok_or(CodecError::GobMalformed("section offset overflow"))?;
        let section_end = section_start
            .checked_add(section_length)
            .ok_or(CodecError::GobMalformed("section length overflow"))?;
        if section_end > bytes.len() {
            return Err(CodecError::GobMalformed("truncated section"));
        }

        let (encoded_type_id, _) = read_gob_uint(&bytes[section_start..section_end])
            .ok_or(CodecError::GobMalformed("invalid type identifier"))?;
        if encoded_type_id == 0 {
            return Err(CodecError::GobMalformed("zero type identifier"));
        }
        if encoded_type_id & 1 == 0 {
            saw_value = true;
        }
        offset = section_end;
    }

    if saw_value {
        Ok(())
    } else {
        Err(CodecError::GobMalformed("stream has no value"))
    }
}

fn read_gob_uint(bytes: &[u8]) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    if first < 0x80 {
        return Some((u64::from(first), 1));
    }

    let width = usize::from((!first).wrapping_add(1));
    if !(1..=std::mem::size_of::<u64>()).contains(&width) || bytes.len() < width + 1 {
        return None;
    }

    let mut value = 0u64;
    for byte in &bytes[1..=width] {
        value = (value << 8) | u64::from(*byte);
    }

    Some((value, width + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[rstest]
    #[case::json(Codec::Json)]
    #[case::msgpack(Codec::MsgPack)]
    fn it_succeeds_on_serialization_round_trip(#[case] codec: Codec) {
        let message = Greeting {
            name: "Antony".into(),
        };

        let serialized = codec.marshal(&message);
        let round_tripped = codec.unmarshal(serialized.unwrap().as_slice());
        assert_eq!(message, round_tripped.unwrap());
    }

    #[test]
    fn it_serializes_msgpack_structs_as_maps() {
        let message = Greeting {
            name: "Antony".into(),
        };

        let serialized = Codec::MsgPack.marshal(&message).unwrap();
        let decoded: serde_json::Value = rmp_serde::from_slice(&serialized).unwrap();

        assert_eq!(decoded, serde_json::json!({ "Name": "Antony" }));
    }

    #[test]
    fn it_succeeds_on_serialization_round_trip_proto() {
        let message = ProtoGreeting {
            name: "Antony".into(),
        };

        let serialized = ProtoCodec.marshal(&message);
        let round_tripped = ProtoCodec.unmarshal(serialized.unwrap().as_slice());
        assert_eq!(message, round_tripped.unwrap());
    }

    #[test]
    fn it_succeeds_on_serialization_round_trip_raw() {
        let message = b"Antony".to_vec();

        let serialized = RawCodec.marshal(&message);
        let round_tripped = RawCodec.unmarshal(serialized.unwrap().as_slice());
        assert_eq!(message, round_tripped.unwrap());
    }

    #[test]
    fn it_reports_gob_encoding_as_unavailable() {
        let message = Greeting {
            name: "Antony".into(),
        };

        let serialized = GobCodec.marshal(&message);
        assert!(matches!(serialized, Err(CodecError::GobDecoderUnavailable)));
    }

    #[test]
    fn it_reports_valid_gob_decoding_as_unavailable() {
        let decoded: Result<u8, CodecError> = GobCodec.unmarshal(&[3, 6, 0, 1]);
        assert!(matches!(decoded, Err(CodecError::GobDecoderUnavailable)));
    }

    #[test]
    fn it_rejects_malformed_gob_without_unwinding() {
        let result = std::panic::catch_unwind(|| {
            let decoded: Result<Greeting, CodecError> = GobCodec.unmarshal(&[0, 0]);
            decoded
        });

        assert!(matches!(result, Ok(Err(CodecError::GobMalformed(_)))));
    }

    #[test]
    fn it_rejects_trailing_msgpack_values() {
        let decoded: Result<u8, CodecError> = Codec::MsgPack.unmarshal(&[0x01, 0x02]);
        assert!(matches!(
            decoded,
            Err(CodecError::TrailingData("MessagePack"))
        ));
    }

    #[test]
    fn it_rejects_trailing_gob_values() {
        let decoded: Result<u8, CodecError> = GobCodec.unmarshal(&[3, 6, 0, 1, 3, 6, 0, 2]);
        assert!(matches!(decoded, Err(CodecError::TrailingData("Gob"))));
    }

    #[test]
    fn it_succeeds_mapping_to_flags() {
        assert_eq!(Codec::Json.flag(), Flags::CODEC_JSON);
        assert_eq!(Codec::MsgPack.flag(), Flags::CODEC_MSGPACK);
        assert_eq!(ProtoCodec.flag(), Flags::CODEC_PROTO);
        assert_eq!(RawCodec.flag(), Flags::CODEC_RAW);
        assert_eq!(GobCodec.flag(), Flags::CODEC_GOB);
    }

    #[test]
    fn it_succeeds_mapping_codecs() {
        assert_eq!(Codec::from_flags(Flags::CODEC_JSON).unwrap(), Codec::Json);
        assert_eq!(
            Codec::from_flags(Flags::CODEC_MSGPACK).unwrap(),
            Codec::MsgPack
        );
        assert_eq!(
            Codec::from_flags(Flags::CODEC_JSON | Flags::ERROR).unwrap(),
            Codec::Json
        );
        assert_eq!(Codec::from_flags(Flags::CODEC_PROTO), None);
        assert_eq!(
            CodecKind::from_flags(Flags::CODEC_GOB).unwrap(),
            CodecKind::Gob
        );
        assert_eq!(
            CodecKind::from_flags(Flags::CODEC_RAW).unwrap(),
            CodecKind::Raw
        );
        assert_eq!(
            CodecKind::from_flags(Flags::CODEC_JSON | Flags::CODEC_MSGPACK),
            None
        );
    }
}
