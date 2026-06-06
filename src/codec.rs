use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_schema::SchemaSerialize;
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
        if flags.contains(Flags::CODEC_PROTO) {
            return Some(CodecKind::Proto);
        }

        if flags.contains(Flags::CODEC_JSON) {
            return Some(CodecKind::Json);
        }

        if flags.contains(Flags::CODEC_RAW) {
            return Some(CodecKind::Raw);
        }

        if flags.contains(Flags::CODEC_MSGPACK) {
            return Some(CodecKind::MsgPack);
        }

        if flags.contains(Flags::CODEC_GOB) {
            return Some(CodecKind::Gob);
        }

        None
    }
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
    Gob(gob::Error),
    GobEmpty,
    RawExpected,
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

impl From<gob::Error> for CodecError {
    fn from(err: gob::Error) -> Self {
        CodecError::Gob(err)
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

impl<T: SchemaSerialize> Marshal<T> for GobCodec {
    fn marshal(&self, value: &T) -> Result<Vec<u8>, CodecError> {
        let mut buffer = Vec::new();
        {
            let mut stream = gob::StreamSerializer::new_with_write(&mut buffer);
            stream.serialize(value)?;
        }
        Ok(buffer)
    }
}

pub trait Unmarshal<T> {
    fn unmarshal(&self, bytes: &[u8]) -> Result<T, CodecError>;
}

impl<T: DeserializeOwned> Unmarshal<T> for Codec {
    fn unmarshal(&self, bytes: &[u8]) -> Result<T, CodecError> {
        match self {
            Codec::Json => Ok(serde_json::from_slice(bytes)?),
            Codec::MsgPack => Ok(rmp_serde::from_slice(bytes)?),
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

impl<T: DeserializeOwned> Unmarshal<T> for GobCodec {
    fn unmarshal(&self, bytes: &[u8]) -> Result<T, CodecError> {
        let cursor = Cursor::new(bytes);
        let mut stream = gob::StreamDeserializer::new(cursor);
        stream.deserialize()?.ok_or(CodecError::GobEmpty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::rstest;
    use serde::{Deserialize, Serialize};
    use serde_schema_derive::SchemaSerialize;

    #[derive(Serialize, Deserialize, Debug, PartialEq, SchemaSerialize)]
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
    fn it_succeeds_on_serialization_round_trip_gob() {
        let message = Greeting {
            name: "Antony".into(),
        };

        let serialized = GobCodec.marshal(&message);
        let round_tripped = GobCodec.unmarshal(serialized.unwrap().as_slice());
        assert_eq!(message, round_tripped.unwrap());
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
    }
}
