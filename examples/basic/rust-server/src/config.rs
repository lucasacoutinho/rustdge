use std::time::Duration;

#[cfg(unix)]
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    pub endpoint: Endpoint,
    pub codec: CodecMode,
    pub max_clients: usize,
    pub max_payload_size: usize,
    pub request_timeout: Duration,
}

#[derive(Debug, Clone)]
pub enum Endpoint {
    Tcp(String),
    #[cfg(unix)]
    Unix(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecMode {
    Json,
    MsgPack,
    Proto,
    Raw,
}

impl Config {
    pub fn from_env() -> Self {
        let addr = std::env::var("RUSTDGE_ADDR").unwrap_or_else(|_| "0.0.0.0:6001".to_string());
        let codec = std::env::var("RUSTDGE_CODEC")
            .ok()
            .as_deref()
            .map(parse_codec)
            .unwrap_or(CodecMode::Json);
        let max_clients = read_env("RUSTDGE_MAX_CLIENTS", 1024);
        let max_payload_size = read_env(
            "RUSTDGE_MAX_PAYLOAD_BYTES",
            rustdge::DEFAULT_MAX_PAYLOAD_SIZE,
        );
        let request_timeout_ms = read_env("RUSTDGE_REQUEST_TIMEOUT_MS", 30_000);

        Config {
            endpoint: parse_endpoint(&addr),
            codec,
            max_clients,
            max_payload_size,
            request_timeout: Duration::from_millis(request_timeout_ms),
        }
    }
}

fn parse_endpoint(addr: &str) -> Endpoint {
    #[cfg(unix)]
    if let Some(path) = addr.strip_prefix("unix://") {
        return Endpoint::Unix(PathBuf::from(path));
    }

    Endpoint::Tcp(addr.to_string())
}

fn parse_codec(value: &str) -> CodecMode {
    match value.to_ascii_lowercase().as_str() {
        "json" => CodecMode::Json,
        "msgpack" | "msg-pack" | "messagepack" => CodecMode::MsgPack,
        "proto" | "protobuf" => CodecMode::Proto,
        "raw" => CodecMode::Raw,
        other => panic!("unsupported RUSTDGE_CODEC: {other}"),
    }
}

fn read_env<T>(key: &str, default: T) -> T
where
    T: std::str::FromStr,
{
    std::env::var(key)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}
