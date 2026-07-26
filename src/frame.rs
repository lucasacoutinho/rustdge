use bitflags::bitflags;
use std::io::{Read, Write};

pub const WORD: usize = 4;
pub const BASE_HEADER_WORDS: u8 = 3;
pub const BASE_HEADER_LEN: usize = BASE_HEADER_WORDS as usize * WORD;
pub const OPTIONS_MAX_SIZE: usize = 40;
pub const OPTIONS_MAX: usize = OPTIONS_MAX_SIZE / WORD;
pub const VERSION_1: u8 = 1;
pub const DEFAULT_MAX_PAYLOAD_SIZE: usize = 64 * 1024 * 1024;

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Flags: u8 {
        const CONTROL = 0x01;
        const CODEC_RAW = 0x04;
        const CODEC_JSON = 0x08;
        const CODEC_MSGPACK = 0x10;
        const CODEC_GOB = 0x20;
        const ERROR = 0x40;
        const CODEC_PROTO = 0x80;
    }
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct StreamFlags: u8 {
        const STREAM = 0x01;
        const STOP = 0x02;
        const PING = 0x04;
        const PONG = 0x08;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub version: u8,
    pub header_length: u8,
    pub flags: Flags,
    pub stream_flags: StreamFlags,
    pub payload_length: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub header: Header,
    pub payload: Vec<u8>,
    pub options: Vec<u32>,
}

impl Frame {
    pub fn new(version: u8, flags: Flags, options: Vec<u32>, payload: Vec<u8>) -> Self {
        Self::with_stream_flags(version, flags, StreamFlags::empty(), options, payload)
    }

    pub fn with_stream_flags(
        version: u8,
        flags: Flags,
        stream_flags: StreamFlags,
        options: Vec<u32>,
        payload: Vec<u8>,
    ) -> Self {
        assert!(
            options.len() <= OPTIONS_MAX,
            "header options limited by 40 bytes"
        );

        assert!(payload.len() <= u32::MAX as usize, "payload too large");

        let header = Header {
            version,
            header_length: BASE_HEADER_WORDS + options.len() as u8,
            flags,
            stream_flags,
            payload_length: payload.len() as u32,
        };

        Frame {
            header,
            payload,
            options,
        }
    }

    pub fn empty() -> Self {
        Self::new(VERSION_1, Flags::empty(), Vec::new(), Vec::new())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        build_frame_with_stream_flags(
            self.header.version,
            self.header.flags,
            self.header.stream_flags,
            &self.payload,
            &self.options,
        )
    }

    pub fn write_to<W>(&self, writer: &mut W) -> std::io::Result<()>
    where
        W: Write,
    {
        write_frame_parts(
            writer,
            self.header.version,
            self.header.flags,
            self.header.stream_flags,
            &self.options,
            &self.payload,
        )
    }

    #[cfg(feature = "tokio")]
    pub async fn write_to_async<W>(&self, writer: &mut W) -> std::io::Result<()>
    where
        W: tokio::io::AsyncWrite + Unpin,
    {
        write_frame_parts_async(
            writer,
            self.header.version,
            self.header.flags,
            self.header.stream_flags,
            &self.options,
            &self.payload,
        )
        .await
    }

    pub fn set_stream(&mut self) {
        self.header.stream_flags.insert(StreamFlags::STREAM);
    }

    pub fn set_stop(&mut self) {
        self.header.stream_flags.insert(StreamFlags::STOP);
    }

    pub fn set_ping(&mut self) {
        self.header.stream_flags.insert(StreamFlags::PING);
    }

    pub fn set_pong(&mut self) {
        self.header.stream_flags.insert(StreamFlags::PONG);
    }

    pub fn is_stream(&self) -> bool {
        self.header.stream_flags.contains(StreamFlags::STREAM)
    }

    pub fn is_stop(&self) -> bool {
        self.header.stream_flags.contains(StreamFlags::STOP)
    }

    pub fn is_ping(&self) -> bool {
        self.header.stream_flags.contains(StreamFlags::PING)
    }

    pub fn is_pong(&self) -> bool {
        self.header.stream_flags.contains(StreamFlags::PONG)
    }
}

#[derive(Debug)]
pub enum FrameError {
    BadCRC,
    TooShort,
    InvalidHeaderLength(u8),
    TooManyOptions(usize),
    PayloadTooLarge(usize),
    Closed,
    Io(std::io::Error),
    UnknownFlags(u8),
}

impl From<std::io::Error> for FrameError {
    fn from(err: std::io::Error) -> Self {
        FrameError::Io(err)
    }
}

pub const fn version(b0: u8) -> u8 {
    b0 >> 4
}

pub const fn header_words(b0: u8) -> u8 {
    b0 & 0x0f
}

pub const fn pack_byte0(version: u8, header_length: u8) -> u8 {
    ((version & 0x0f) << 4) | (header_length & 0x0f)
}

pub fn verify_crc32(header: [u8; BASE_HEADER_LEN]) -> bool {
    let checksum = crc32fast::hash(&header[0..6]);
    let stored_checksum = u32::from_le_bytes(header[6..10].try_into().unwrap());
    checksum == stored_checksum
}

pub fn build_header(
    version: u8,
    header_length: u8,
    flags: Flags,
    payload_length: u32,
) -> [u8; BASE_HEADER_LEN] {
    build_header_with_stream_flags(
        version,
        header_length,
        flags,
        StreamFlags::empty(),
        payload_length,
    )
}

pub fn build_header_with_stream_flags(
    version: u8,
    header_length: u8,
    flags: Flags,
    stream_flags: StreamFlags,
    payload_length: u32,
) -> [u8; BASE_HEADER_LEN] {
    let mut header = [0; BASE_HEADER_LEN];

    header[0] = pack_byte0(version, header_length);
    header[1] = flags.bits();
    header[2..6].copy_from_slice(&payload_length.to_le_bytes());
    header[10] = stream_flags.bits();

    let checksum = crc32fast::hash(&header[0..6]);
    header[6..10].copy_from_slice(&checksum.to_le_bytes());

    header
}

pub fn parse_header(header: [u8; BASE_HEADER_LEN]) -> Result<Header, FrameError> {
    let flags = Flags::from_bits(header[1]).ok_or(FrameError::UnknownFlags(header[1]))?;

    if !verify_crc32(header) {
        return Err(FrameError::BadCRC);
    }

    let header_length = header_words(header[0]);
    if !(BASE_HEADER_WORDS..=(BASE_HEADER_WORDS + OPTIONS_MAX as u8)).contains(&header_length) {
        return Err(FrameError::InvalidHeaderLength(header_length));
    }

    Ok(Header {
        version: version(header[0]),
        header_length,
        flags,
        stream_flags: StreamFlags::from_bits_truncate(header[10]),
        payload_length: u32::from_le_bytes(header[2..6].try_into().unwrap()),
    })
}

pub fn build_frame(version: u8, flags: Flags, payload: &[u8], options: &[u32]) -> Vec<u8> {
    build_frame_with_stream_flags(version, flags, StreamFlags::empty(), payload, options)
}

pub fn build_frame_with_stream_flags(
    version: u8,
    flags: Flags,
    stream_flags: StreamFlags,
    payload: &[u8],
    options: &[u32],
) -> Vec<u8> {
    assert!(
        options.len() <= OPTIONS_MAX,
        "header options limited by 40 bytes"
    );
    assert!(payload.len() <= u32::MAX as usize, "payload too large");

    let header_length = BASE_HEADER_WORDS + options.len() as u8;
    let mut frame = build_header_with_stream_flags(
        version,
        header_length,
        flags,
        stream_flags,
        payload.len() as u32,
    )
    .to_vec();

    for opt in options {
        frame.extend_from_slice(&opt.to_le_bytes());
    }

    frame.extend_from_slice(payload);
    frame
}

pub fn parse_frame(frame: &[u8]) -> Result<Frame, FrameError> {
    if frame.len() < BASE_HEADER_LEN {
        return Err(FrameError::TooShort);
    }

    let header_bytes: [u8; BASE_HEADER_LEN] = frame[0..BASE_HEADER_LEN].try_into().unwrap();
    let header = parse_header(header_bytes)?;

    let options_count = (header.header_length - BASE_HEADER_WORDS) as usize;
    if options_count > OPTIONS_MAX {
        return Err(FrameError::TooManyOptions(options_count));
    }

    let payload_length =
        usize::try_from(header.payload_length).map_err(|_| FrameError::TooShort)?;
    let (payload_start, payload_end) = checked_payload_bounds(options_count, payload_length)?;
    if frame.len() < payload_end {
        return Err(FrameError::TooShort);
    }

    let options = frame[BASE_HEADER_LEN..payload_start]
        .chunks_exact(WORD)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
        .collect();

    let payload = frame[payload_start..payload_end].to_vec();

    Ok(Frame {
        header,
        payload,
        options,
    })
}

fn checked_payload_bounds(
    options_count: usize,
    payload_length: usize,
) -> Result<(usize, usize), FrameError> {
    let options_length = options_count
        .checked_mul(WORD)
        .ok_or(FrameError::TooShort)?;
    let payload_start = BASE_HEADER_LEN
        .checked_add(options_length)
        .ok_or(FrameError::TooShort)?;
    let payload_end = payload_start
        .checked_add(payload_length)
        .ok_or(FrameError::TooShort)?;

    Ok((payload_start, payload_end))
}

pub fn write_frame(writer: &mut impl Write, frame: &[u8]) -> std::io::Result<()> {
    writer.write_all(frame)
}

pub fn write_frame_parts<W>(
    writer: &mut W,
    version: u8,
    flags: Flags,
    stream_flags: StreamFlags,
    options: &[u32],
    payload: &[u8],
) -> std::io::Result<()>
where
    W: Write,
{
    assert!(
        options.len() <= OPTIONS_MAX,
        "header options limited by 40 bytes"
    );
    assert!(payload.len() <= u32::MAX as usize, "payload too large");

    let header = build_header_with_stream_flags(
        version,
        BASE_HEADER_WORDS + options.len() as u8,
        flags,
        stream_flags,
        payload.len() as u32,
    );
    let header_options = header_options_bytes(header, options);
    writer.write_all(header_options.as_slice())?;
    writer.write_all(payload)
}

struct HeaderOptionsBuffer {
    bytes: [u8; BASE_HEADER_LEN + OPTIONS_MAX_SIZE],
    len: usize,
}

impl HeaderOptionsBuffer {
    fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

fn header_options_bytes(header: [u8; BASE_HEADER_LEN], options: &[u32]) -> HeaderOptionsBuffer {
    let mut bytes = [0; BASE_HEADER_LEN + OPTIONS_MAX_SIZE];
    bytes[..BASE_HEADER_LEN].copy_from_slice(&header);

    for (idx, option) in options.iter().enumerate() {
        let start = BASE_HEADER_LEN + idx * WORD;
        bytes[start..start + WORD].copy_from_slice(&option.to_le_bytes());
    }

    HeaderOptionsBuffer {
        bytes,
        len: BASE_HEADER_LEN + options.len() * WORD,
    }
}

#[cfg(feature = "tokio")]
pub async fn write_frame_async<W>(writer: &mut W, frame: &[u8]) -> std::io::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::AsyncWriteExt;

    writer.write_all(frame).await
}

#[cfg(feature = "tokio")]
pub async fn write_frame_parts_async<W>(
    writer: &mut W,
    version: u8,
    flags: Flags,
    stream_flags: StreamFlags,
    options: &[u32],
    payload: &[u8],
) -> std::io::Result<()>
where
    W: tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::AsyncWriteExt;

    assert!(
        options.len() <= OPTIONS_MAX,
        "header options limited by 40 bytes"
    );
    assert!(payload.len() <= u32::MAX as usize, "payload too large");

    let header = build_header_with_stream_flags(
        version,
        BASE_HEADER_WORDS + options.len() as u8,
        flags,
        stream_flags,
        payload.len() as u32,
    );
    let header_options = header_options_bytes(header, options);
    writer.write_all(header_options.as_slice()).await?;
    writer.write_all(payload).await
}

pub fn read_frame(reader: &mut impl Read) -> Result<Frame, FrameError> {
    read_frame_with_max_payload_size(reader, DEFAULT_MAX_PAYLOAD_SIZE)
}

pub fn read_frame_with_max_payload_size(
    reader: &mut impl Read,
    max_payload_size: usize,
) -> Result<Frame, FrameError> {
    let mut buffer = [0; BASE_HEADER_LEN];
    reader.read_exact(&mut buffer)?;
    let header = parse_header(buffer)?;

    let options_count = (header.header_length - BASE_HEADER_WORDS) as usize;
    if options_count > OPTIONS_MAX {
        return Err(FrameError::TooManyOptions(options_count));
    }

    let mut options_buffer = [0; OPTIONS_MAX_SIZE];
    let options_len = options_count * WORD;
    reader.read_exact(&mut options_buffer[..options_len])?;
    let options = options_buffer[..options_len]
        .chunks_exact(WORD)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
        .collect();

    validate_payload_size(&header, max_payload_size)?;

    let mut payload = vec![0; header.payload_length as usize];
    reader.read_exact(&mut payload)?;

    Ok(Frame {
        header,
        payload,
        options,
    })
}

#[cfg(feature = "tokio")]
pub async fn read_frame_async<R>(reader: &mut R) -> Result<Frame, FrameError>
where
    R: tokio::io::AsyncRead + Unpin,
{
    read_frame_async_with_max_payload_size(reader, DEFAULT_MAX_PAYLOAD_SIZE).await
}

#[cfg(feature = "tokio")]
pub async fn read_frame_async_with_max_payload_size<R>(
    reader: &mut R,
    max_payload_size: usize,
) -> Result<Frame, FrameError>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;

    let mut buffer = [0; BASE_HEADER_LEN];
    reader.read_exact(&mut buffer).await?;
    let header = parse_header(buffer)?;

    let options_count = (header.header_length - BASE_HEADER_WORDS) as usize;
    if options_count > OPTIONS_MAX {
        return Err(FrameError::TooManyOptions(options_count));
    }

    let mut options_buffer = [0; OPTIONS_MAX_SIZE];
    let options_len = options_count * WORD;
    reader
        .read_exact(&mut options_buffer[..options_len])
        .await?;
    let options = options_buffer[..options_len]
        .chunks_exact(WORD)
        .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
        .collect();

    validate_payload_size(&header, max_payload_size)?;

    let mut payload = vec![0; header.payload_length as usize];
    reader.read_exact(&mut payload).await?;

    Ok(Frame {
        header,
        payload,
        options,
    })
}

fn validate_payload_size(header: &Header, max_payload_size: usize) -> Result<(), FrameError> {
    let payload_length = header.payload_length as usize;

    if payload_length > max_payload_size {
        return Err(FrameError::PayloadTooLarge(payload_length));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn it_returns_latest_version() {
        let result = version(0b0010_0011);
        assert_eq!(result, 2);
    }

    #[test]
    fn it_returns_header_words() {
        let result = header_words(0b0010_0011);
        assert_eq!(result, 3);
    }

    #[test]
    fn it_packs_byte0() {
        let result = pack_byte0(2, 3);
        assert_eq!(result, 0b0010_0011);
    }

    #[test]
    fn it_packs_byte0_with_header_length_overflow() {
        let result = pack_byte0(2, 19);
        assert_eq!(version(result), 2);
        assert_eq!(header_words(result), 3);
    }

    #[test]
    fn it_combines_flags() {
        let result = Flags::ERROR | Flags::CODEC_JSON;
        assert_eq!(result.bits(), 0x48);
    }

    #[test]
    fn it_accepts_upstream_gob_flag() {
        let flag = Flags::from_bits(0x20).unwrap();
        assert_eq!(flag, Flags::CODEC_GOB);
    }

    #[test]
    fn it_returns_none_for_invalid_flags() {
        assert!(Flags::from_bits(0x02).is_none());
    }

    #[test]
    fn it_matches_endianess() {
        assert_eq!(258u32.to_le_bytes(), [2, 1, 0, 0]);
    }

    #[test]
    fn it_builds_header() {
        let header = build_header(VERSION_1, 3, Flags::ERROR | Flags::CODEC_JSON, 258);
        assert_eq!(header[0], 0b0001_0011);
        assert_eq!(header[1], 0x48);
        assert_eq!(&header[2..6], &[2, 1, 0, 0]);
        assert_eq!(
            &header[6..10],
            &crc32fast::hash(&header[0..6]).to_le_bytes()
        );
    }

    #[test]
    fn it_builds_header_with_stream_flags() {
        let header = build_header_with_stream_flags(
            VERSION_1,
            3,
            Flags::CODEC_RAW,
            StreamFlags::STREAM | StreamFlags::PING,
            0,
        );
        assert_eq!(header[10], 0x05);
        assert!(verify_crc32(header));
    }

    #[test]
    fn it_succeeds_crc_verification() {
        let header = build_header(VERSION_1, 3, Flags::ERROR | Flags::CODEC_JSON, 258);
        assert!(verify_crc32(header));
    }

    #[test]
    fn it_fails_crc_verification_with_modified_header() {
        let mut header = build_header(VERSION_1, 3, Flags::ERROR | Flags::CODEC_JSON, 258);
        header[3] ^= 1;
        assert!(!verify_crc32(header));
    }

    #[test]
    fn it_succeeds_parsing_header() {
        let header = build_header(VERSION_1, 3, Flags::ERROR | Flags::CODEC_JSON, 258);
        let parsed = parse_header(header).unwrap();
        assert_eq!(parsed.version, VERSION_1);
        assert_eq!(parsed.header_length, 3);
        assert!(parsed.flags.contains(Flags::ERROR));
        assert!(parsed.flags.contains(Flags::CODEC_JSON));
        assert_eq!(parsed.payload_length, 258);
    }

    #[test]
    fn it_fails_parsing_with_bad_crc() {
        let mut header = build_header(VERSION_1, 3, Flags::ERROR | Flags::CODEC_JSON, 258);
        header[3] ^= 1;
        let result = parse_header(header);
        assert!(matches!(result.unwrap_err(), FrameError::BadCRC));
    }

    #[test]
    fn it_fails_parsing_with_unknown_flags_before_crc() {
        let mut header = build_header(VERSION_1, 3, Flags::ERROR | Flags::CODEC_JSON, 258);
        header[1] = 0x02;

        let result = parse_header(header);
        assert!(matches!(
            result.unwrap_err(),
            FrameError::UnknownFlags(0x02)
        ));
    }

    #[test]
    fn it_succeeds_building_frame() {
        let payload = b"hello";
        let frame = build_frame(VERSION_1, Flags::ERROR | Flags::CODEC_JSON, payload, &[]);
        assert_eq!(frame.len(), BASE_HEADER_LEN + payload.len());
    }

    #[test]
    fn it_succeeds_parsing_frame() {
        let payload = b"hello";
        let buffer = build_frame(VERSION_1, Flags::ERROR | Flags::CODEC_JSON, payload, &[]);
        let frame = parse_frame(&buffer).unwrap();
        assert_eq!(frame.header.version, VERSION_1);
        assert_eq!(frame.header.header_length, 3);
        assert!(frame.header.flags.contains(Flags::ERROR));
        assert!(frame.header.flags.contains(Flags::CODEC_JSON));
        assert_eq!(frame.header.payload_length, payload.len() as u32);
        assert_eq!(frame.payload, payload);
    }

    #[test]
    fn it_fails_parsing_frame_with_short_buffer() {
        let buffer = build_frame(VERSION_1, Flags::ERROR | Flags::CODEC_JSON, b"hello", &[]);
        let result = parse_frame(&buffer[0..10]);
        assert!(matches!(result.unwrap_err(), FrameError::TooShort));
    }

    #[test]
    fn it_fails_parsing_frame_with_short_payload() {
        let buffer = build_frame(VERSION_1, Flags::ERROR | Flags::CODEC_JSON, b"hello", &[]);
        let result = parse_frame(&buffer[0..15]);
        assert!(matches!(result.unwrap_err(), FrameError::TooShort));
    }

    #[test]
    fn it_rejects_overflowing_payload_bounds() {
        let result = checked_payload_bounds(OPTIONS_MAX, usize::MAX);

        assert!(matches!(result, Err(FrameError::TooShort)));
    }

    #[test]
    fn it_succeeds_writing_frame() {
        let mut buf = Vec::new();
        let frame = build_frame(VERSION_1, Flags::ERROR | Flags::CODEC_JSON, b"hello", &[]);
        write_frame(&mut buf, &frame).unwrap();
        assert_eq!(buf, frame);
    }

    #[test]
    fn it_succeeds_writing_frame_without_prebuilding_bytes() {
        let mut buf = Vec::new();
        let frame = Frame::new(
            VERSION_1,
            Flags::ERROR | Flags::CODEC_JSON,
            vec![0xAABBCCDD, 0x11223344],
            b"hello".to_vec(),
        );

        frame.write_to(&mut buf).unwrap();

        assert_eq!(buf, frame.to_bytes());
    }

    #[test]
    fn it_succeeds_reading_frame() {
        let frame = build_frame(VERSION_1, Flags::ERROR | Flags::CODEC_JSON, b"hello", &[]);
        let mut cursor = Cursor::new(frame);
        let parsed = read_frame(&mut cursor).unwrap();
        assert_eq!(parsed.header.version, VERSION_1);
        assert_eq!(parsed.header.header_length, 3);
        assert!(parsed.header.flags.contains(Flags::ERROR));
        assert!(parsed.header.flags.contains(Flags::CODEC_JSON));
        assert_eq!(parsed.header.payload_length, 5);
        assert_eq!(parsed.payload, b"hello");
    }

    #[test]
    fn it_rejects_reading_frame_over_max_payload_size() {
        let frame = build_frame(VERSION_1, Flags::ERROR | Flags::CODEC_JSON, b"hello", &[]);
        let mut cursor = Cursor::new(frame);
        let result = read_frame_with_max_payload_size(&mut cursor, 4);

        assert!(matches!(result, Err(FrameError::PayloadTooLarge(5))));
    }

    #[test]
    fn it_succeeds_building_frame_with_options() {
        let payload = b"hello";
        let options = [0xAABBCCDD, 0x11223344];
        let frame = build_frame(
            VERSION_1,
            Flags::ERROR | Flags::CODEC_JSON,
            payload,
            &options,
        );
        assert_eq!(header_words(frame[0]), 5);
        assert_eq!(frame[12..16], options[0].to_le_bytes());
        assert_eq!(frame[16..20], options[1].to_le_bytes());
        assert_eq!(frame[20..], payload.to_vec());
        assert_eq!(
            frame.len(),
            BASE_HEADER_LEN + options.len() * WORD + payload.len()
        );
    }

    #[test]
    fn it_succeeds_parsing_frame_with_options() {
        let payload = b"hello";
        let options = [0xAABBCCDD, 0x11223344];
        let buffer = build_frame(
            VERSION_1,
            Flags::ERROR | Flags::CODEC_JSON,
            payload,
            &options,
        );
        let frame = parse_frame(&buffer).unwrap();
        assert_eq!(frame.header.version, VERSION_1);
        assert_eq!(frame.header.header_length, 5);
        assert!(frame.header.flags.contains(Flags::ERROR));
        assert!(frame.header.flags.contains(Flags::CODEC_JSON));
        assert_eq!(frame.header.payload_length, payload.len() as u32);
        assert_eq!(frame.options, options.to_vec());
        assert_eq!(frame.payload, payload);
    }

    #[test]
    fn it_fails_parsing_frame_with_short_options() {
        let payload = b"hello";
        let options = [0xAABBCCDD, 0x11223344];
        let buffer = build_frame(
            VERSION_1,
            Flags::ERROR | Flags::CODEC_JSON,
            payload,
            &options,
        );
        let result = parse_frame(&buffer[0..14]);
        assert!(matches!(result.unwrap_err(), FrameError::TooShort));
    }

    #[test]
    fn it_succeeds_reading_frame_with_options() {
        let payload = b"hello";
        let options = [0xAABBCCDD, 0x11223344];
        let buffer = build_frame(
            VERSION_1,
            Flags::ERROR | Flags::CODEC_JSON,
            payload,
            &options,
        );
        let mut cursor = Cursor::new(buffer);
        let parsed = read_frame(&mut cursor).unwrap();
        assert_eq!(parsed.header.version, VERSION_1);
        assert_eq!(parsed.header.header_length, 5);
        assert!(parsed.header.flags.contains(Flags::ERROR));
        assert!(parsed.header.flags.contains(Flags::CODEC_JSON));
        assert_eq!(parsed.header.payload_length, payload.len() as u32);
        assert_eq!(parsed.options, options.to_vec());
        assert_eq!(parsed.payload, payload);
    }

    #[test]
    fn it_succeeds_converting_frame_to_bytes() {
        let payload = b"hello";
        let options = [0xAABBCCDD, 0x11223344];
        let frame = Frame::new(
            VERSION_1,
            Flags::ERROR | Flags::CODEC_JSON,
            options.to_vec(),
            payload.to_vec(),
        );
        let bytes = frame.to_bytes();
        let parsed = parse_frame(&bytes).unwrap();
        assert_eq!(parsed.header.version, VERSION_1);
        assert_eq!(parsed.header.header_length, 5);
        assert!(parsed.header.flags.contains(Flags::ERROR));
        assert!(parsed.header.flags.contains(Flags::CODEC_JSON));
        assert_eq!(parsed.header.payload_length, payload.len() as u32);
        assert_eq!(parsed.options, options.to_vec());
        assert_eq!(parsed.payload, payload);
    }

    #[test]
    fn it_preserves_stream_bits_in_frame_round_trip() {
        let payload = b"hello";
        let frame = Frame::with_stream_flags(
            VERSION_1,
            Flags::CODEC_RAW,
            StreamFlags::STREAM | StreamFlags::STOP,
            vec![7],
            payload.to_vec(),
        );

        let parsed = parse_frame(&frame.to_bytes()).unwrap();

        assert!(parsed.is_stream());
        assert!(parsed.is_stop());
        assert!(!parsed.is_ping());
        assert_eq!(parsed.payload, payload);
    }

    #[test]
    fn it_matches_goridge_v4_frame_fixture() {
        let payload = b"abc";
        let frame = Frame::with_stream_flags(
            VERSION_1,
            Flags::CONTROL | Flags::CODEC_GOB,
            StreamFlags::STREAM | StreamFlags::PING,
            vec![323423432, 1213231],
            payload.to_vec(),
        );

        #[rustfmt::skip]
        let upstream = vec![
            0x15, 0x21, 0x03, 0x00, 0x00, 0x00, 0xd1, 0x9b,
            0xcd, 0x0c, 0x05, 0x00, 0xc8, 0x0c, 0x47, 0x13,
            0x2f, 0x83, 0x12, 0x00, 0x61, 0x62, 0x63,
        ];

        assert_eq!(frame.to_bytes(), upstream);
        let parsed = parse_frame(&upstream).unwrap();
        assert_eq!(parsed, frame);
    }
}
