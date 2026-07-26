use rustdge::{AsyncSocketRelay, Codec, FrameError, RpcServer, ServerError};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::{self, ErrorKind};
use std::net::{TcpStream, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::net::UnixStream as StdUnixStream;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

const DEFAULT_ADDR: &str = "127.0.0.1:6020";
const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);
const BLOCKING_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to build Tokio runtime");
    let exit_code = runtime.block_on(run_main());
    runtime.shutdown_timeout(BLOCKING_SHUTDOWN_TIMEOUT);
    exit_code
}

async fn run_main() -> ExitCode {
    let config = Config::from_env();

    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        if let Err(err) = check_health(&config) {
            eprintln!("healthcheck failed: {err}");
            return ExitCode::FAILURE;
        }

        return ExitCode::SUCCESS;
    }

    if let Err(err) = run(config).await {
        eprintln!("server failed: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

async fn run(config: Config) -> io::Result<()> {
    let service = Arc::new(LaravelBridgeService::new("rustdge-laravel-rpc-app"));
    let mut server = RpcServer::new(Codec::Json);
    LaravelBridgeService::register_rpc(&mut server, service);

    run_server(config, server).await
}

async fn run_server(config: Config, server: RpcServer<Codec>) -> io::Result<()> {
    let clients = Arc::new(Semaphore::new(config.max_clients));
    let handler_slots = Arc::new(Semaphore::new(config.max_clients));
    let server = Arc::new(server);

    match config.endpoint {
        Endpoint::Tcp(addr) => {
            run_tcp(
                addr,
                server,
                clients,
                handler_slots,
                config.request_timeout,
                config.max_payload_size,
            )
            .await
        }
        #[cfg(unix)]
        Endpoint::Unix(path) => {
            run_unix(
                path,
                server,
                clients,
                handler_slots,
                config.request_timeout,
                config.max_payload_size,
            )
            .await
        }
    }
}

async fn run_tcp(
    addr: String,
    server: Arc<RpcServer<Codec>>,
    clients: Arc<Semaphore>,
    handler_slots: Arc<Semaphore>,
    request_timeout: Duration,
    max_payload_size: usize,
) -> io::Result<()> {
    let listener = TcpListener::bind(&addr).await?;
    let shutdown = tokio::signal::ctrl_c();

    eprintln!("rustdge Laravel RPC app listening on tcp://{addr}");
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            signal = &mut shutdown => {
                if let Err(err) = signal {
                    eprintln!("shutdown signal failed: {err}");
                }

                break;
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    let Ok(permit) = clients.clone().try_acquire_owned() else {
                        eprintln!("client {peer} rejected: too many active clients");
                        continue;
                    };
                    let server = server.clone();
                    let handler_slots = handler_slots.clone();

                    tokio::spawn(async move {
                        serve_client(
                            stream,
                            peer.to_string(),
                            server,
                            handler_slots,
                            request_timeout,
                            max_payload_size,
                            permit,
                        ).await;
                    });
                }
                Err(err) => eprintln!("accept failed: {err}"),
            }
        }
    }

    Ok(())
}

#[cfg(unix)]
async fn run_unix(
    path: PathBuf,
    server: Arc<RpcServer<Codec>>,
    clients: Arc<Semaphore>,
    handler_slots: Arc<Semaphore>,
    request_timeout: Duration,
    max_payload_size: usize,
) -> io::Result<()> {
    prepare_unix_socket(&path)?;
    let listener = UnixListener::bind(&path)?;
    let shutdown = tokio::signal::ctrl_c();

    eprintln!(
        "rustdge Laravel RPC app listening on unix://{}",
        path.display()
    );
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            signal = &mut shutdown => {
                if let Err(err) = signal {
                    eprintln!("shutdown signal failed: {err}");
                }

                break;
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let peer = format!("unix://{}", path.display());
                    let Ok(permit) = clients.clone().try_acquire_owned() else {
                        eprintln!("client {peer} rejected: too many active clients");
                        continue;
                    };
                    let server = server.clone();
                    let handler_slots = handler_slots.clone();

                    tokio::spawn(async move {
                        serve_client(
                            stream,
                            peer,
                            server,
                            handler_slots,
                            request_timeout,
                            max_payload_size,
                            permit,
                        ).await;
                    });
                }
                Err(err) => eprintln!("accept failed: {err}"),
            }
        }
    }

    remove_unix_socket(&path)?;
    Ok(())
}

#[cfg(unix)]
fn prepare_unix_socket(path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    remove_unix_socket(path)
}

#[cfg(unix)]
fn remove_unix_socket(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

#[derive(Debug)]
enum ServeRequestError {
    Server(ServerError),
    Join(tokio::task::JoinError),
    HandlerCapacityClosed,
}

async fn serve_client<T>(
    stream: T,
    peer: String,
    server: Arc<RpcServer<Codec>>,
    handler_slots: Arc<Semaphore>,
    request_timeout: Duration,
    max_payload_size: usize,
    _permit: OwnedSemaphorePermit,
) where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut stream = BufReader::new(stream);

    loop {
        match stream.fill_buf().await {
            Ok([]) => break,
            Ok(_) => {}
            Err(err) if is_disconnect(&err) => break,
            Err(err) => {
                eprintln!("client {peer} failed while waiting for a request: {err}");
                break;
            }
        }

        let serve_request = async {
            let mut relay = AsyncSocketRelay::with_max_payload_size(&mut stream, max_payload_size);
            let request = relay
                .receive()
                .await
                .map_err(ServerError::from)
                .map_err(ServeRequestError::Server)?;
            let handler_permit = handler_slots
                .clone()
                .acquire_owned()
                .await
                .map_err(|_| ServeRequestError::HandlerCapacityClosed)?;
            let server = server.clone();
            let handler_task = tokio::task::spawn_blocking(move || {
                let _handler_permit = handler_permit;
                server.handle_frame(&request)
            });
            let response = handler_task
                .await
                .map_err(ServeRequestError::Join)?
                .map_err(ServeRequestError::Server)?;
            relay
                .send(&response)
                .await
                .map_err(ServerError::from)
                .map_err(ServeRequestError::Server)?;
            Ok::<(), ServeRequestError>(())
        };

        match tokio::time::timeout(request_timeout, serve_request).await {
            Ok(Ok(())) => {}
            Ok(Err(ServeRequestError::Server(ServerError::Frame(FrameError::Io(err)))))
                if is_disconnect(&err) =>
            {
                break;
            }
            Ok(Err(ServeRequestError::Server(err))) => {
                eprintln!("client {peer} failed: {err:?}");
                break;
            }
            Ok(Err(ServeRequestError::Join(err))) => {
                eprintln!("client {peer} handler task failed: {err}");
                break;
            }
            Ok(Err(ServeRequestError::HandlerCapacityClosed)) => {
                eprintln!("client {peer} failed: handler capacity is closed");
                break;
            }
            Err(_) => {
                eprintln!("client {peer} timed out after {request_timeout:?}");
                break;
            }
        }
    }
}

fn is_disconnect(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionReset
            | ErrorKind::BrokenPipe
    )
}

#[derive(Debug, Clone)]
struct Config {
    endpoint: Endpoint,
    max_clients: usize,
    max_payload_size: usize,
    request_timeout: Duration,
}

#[derive(Debug, Clone)]
enum Endpoint {
    Tcp(String),
    #[cfg(unix)]
    Unix(PathBuf),
}

impl Config {
    fn from_env() -> Self {
        let addr = std::env::var("RUSTDGE_ADDR").unwrap_or_else(|_| DEFAULT_ADDR.to_string());
        let max_clients = read_env("RUSTDGE_MAX_CLIENTS", 256);
        let max_payload_size = read_env(
            "RUSTDGE_MAX_PAYLOAD_BYTES",
            rustdge::DEFAULT_MAX_PAYLOAD_SIZE,
        );
        let request_timeout_ms = read_env("RUSTDGE_REQUEST_TIMEOUT_MS", 30_000);

        Config {
            endpoint: parse_endpoint(&addr),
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

    let addr = addr.strip_prefix("tcp://").unwrap_or(addr);
    Endpoint::Tcp(addr.to_string())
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

fn check_health(config: &Config) -> io::Result<()> {
    match &config.endpoint {
        Endpoint::Tcp(addr) => check_tcp(addr),
        #[cfg(unix)]
        Endpoint::Unix(path) => StdUnixStream::connect(path).map(|_| ()),
    }
}

fn check_tcp(addr: &str) -> io::Result<()> {
    let addr = connectable_tcp_addr(addr);
    let mut addrs = addr.to_socket_addrs()?;
    let socket_addr = addrs
        .next()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "empty TCP address"))?;

    TcpStream::connect_timeout(&socket_addr, CONNECT_TIMEOUT).map(|_| ())
}

fn connectable_tcp_addr(addr: &str) -> String {
    if let Some(port) = addr.strip_prefix("0.0.0.0:") {
        return format!("127.0.0.1:{port}");
    }

    if let Some(port) = addr.strip_prefix("[::]:") {
        return format!("[::1]:{port}");
    }

    addr.to_string()
}

#[derive(Debug, Deserialize, Serialize)]
struct PingRequest {
    message: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct PingResponse {
    ok: bool,
    service: String,
    message: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct CalculateTotalsRequest {
    customer_id: String,
    items: Vec<OrderLine>,
    discount_bps: Option<u16>,
    tax_bps: Option<u16>,
}

#[derive(Debug, Deserialize, Serialize)]
struct OrderLine {
    sku: String,
    unit_price_cents: u64,
    quantity: u32,
}

#[derive(Debug, Deserialize, Serialize)]
struct CalculateTotalsResponse {
    customer_id: String,
    items: Vec<CalculatedLine>,
    subtotal_cents: u64,
    discount_cents: u64,
    tax_cents: u64,
    total_cents: u64,
}

#[derive(Debug, Deserialize, Serialize)]
struct CalculatedLine {
    sku: String,
    unit_price_cents: u64,
    quantity: u32,
    line_total_cents: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AppError {
    EmptyCart,
    InvalidQuantity { sku: String },
    InvalidBasisPoints { field: &'static str, value: u16 },
    Overflow,
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AppError::EmptyCart => write!(f, "order must contain at least one line item"),
            AppError::InvalidQuantity { sku } => {
                write!(f, "quantity for sku {sku} must be greater than zero")
            }
            AppError::InvalidBasisPoints { field, value } => {
                write!(
                    f,
                    "{field} must be between 0 and 10000 basis points, got {value}"
                )
            }
            AppError::Overflow => write!(f, "order totals exceed supported integer range"),
        }
    }
}

struct LaravelBridgeService {
    service_name: String,
}

#[rustdge::rpc_service]
impl LaravelBridgeService {
    fn new(service_name: impl Into<String>) -> Self {
        LaravelBridgeService {
            service_name: service_name.into(),
        }
    }

    #[rpc(method = "App.Ping")]
    pub fn ping(&self, request: PingRequest) -> PingResponse {
        PingResponse {
            ok: true,
            service: self.service_name.clone(),
            message: request.message.unwrap_or_else(|| "pong".to_string()),
        }
    }

    #[rpc(method = "Orders.CalculateTotals")]
    pub fn calculate_totals(
        &self,
        request: CalculateTotalsRequest,
    ) -> Result<CalculateTotalsResponse, AppError> {
        if request.items.is_empty() {
            return Err(AppError::EmptyCart);
        }

        let discount_bps = validate_bps("discount_bps", request.discount_bps.unwrap_or(0))?;
        let tax_bps = validate_bps("tax_bps", request.tax_bps.unwrap_or(0))?;
        let mut subtotal_cents = 0u64;
        let mut items = Vec::with_capacity(request.items.len());

        for item in request.items {
            if item.quantity == 0 {
                return Err(AppError::InvalidQuantity { sku: item.sku });
            }

            let line_total_cents = item
                .unit_price_cents
                .checked_mul(u64::from(item.quantity))
                .ok_or(AppError::Overflow)?;

            subtotal_cents = subtotal_cents
                .checked_add(line_total_cents)
                .ok_or(AppError::Overflow)?;

            items.push(CalculatedLine {
                sku: item.sku,
                unit_price_cents: item.unit_price_cents,
                quantity: item.quantity,
                line_total_cents,
            });
        }

        let discount_cents = cents_by_basis_points(subtotal_cents, discount_bps)?;
        let taxable_cents = subtotal_cents
            .checked_sub(discount_cents)
            .ok_or(AppError::Overflow)?;
        let tax_cents = cents_by_basis_points(taxable_cents, tax_bps)?;
        let total_cents = taxable_cents
            .checked_add(tax_cents)
            .ok_or(AppError::Overflow)?;

        Ok(CalculateTotalsResponse {
            customer_id: request.customer_id,
            items,
            subtotal_cents,
            discount_cents,
            tax_cents,
            total_cents,
        })
    }
}

fn validate_bps(field: &'static str, value: u16) -> Result<u16, AppError> {
    if value > 10_000 {
        return Err(AppError::InvalidBasisPoints { field, value });
    }

    Ok(value)
}

fn cents_by_basis_points(cents: u64, bps: u16) -> Result<u64, AppError> {
    cents
        .checked_mul(u64::from(bps))
        .map(|value| value / 10_000)
        .ok_or(AppError::Overflow)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdge::{Flags, Frame, Marshal, Unmarshal, VERSION_1};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::AsyncWriteExt;

    #[test]
    fn registered_rpc_server_handles_order_total_frames() {
        let server = build_rpc_server();
        let request = request_frame(
            "Orders.CalculateTotals",
            &CalculateTotalsRequest {
                customer_id: "cust-1001".to_string(),
                discount_bps: Some(500),
                tax_bps: Some(825),
                items: vec![OrderLine {
                    sku: "consulting-hour".to_string(),
                    unit_price_cents: 12_500,
                    quantity: 2,
                }],
            },
        );

        let response = server.handle_frame(&request).unwrap();
        assert!(response.header.flags.contains(Flags::CODEC_JSON));
        assert!(!response.header.flags.contains(Flags::ERROR));

        let body = response_body(&response, "Orders.CalculateTotals");
        let decoded: CalculateTotalsResponse = Codec::Json.unmarshal(body).unwrap();
        assert_eq!(decoded.total_cents, 25_709);
    }

    #[test]
    fn calculates_order_totals() {
        let service = LaravelBridgeService::new("test");
        let response = service
            .calculate_totals(CalculateTotalsRequest {
                customer_id: "cust-1001".to_string(),
                discount_bps: Some(500),
                tax_bps: Some(825),
                items: vec![OrderLine {
                    sku: "consulting-hour".to_string(),
                    unit_price_cents: 12_500,
                    quantity: 2,
                }],
            })
            .unwrap();

        assert_eq!(response.subtotal_cents, 25_000);
        assert_eq!(response.discount_cents, 1_250);
        assert_eq!(response.tax_cents, 1_959);
        assert_eq!(response.total_cents, 25_709);
    }

    #[test]
    fn rejects_empty_orders() {
        let service = LaravelBridgeService::new("test");
        let error = service
            .calculate_totals(CalculateTotalsRequest {
                customer_id: "cust-1001".to_string(),
                discount_bps: None,
                tax_bps: None,
                items: Vec::new(),
            })
            .unwrap_err();

        assert_eq!(error, AppError::EmptyCart);
    }

    #[test]
    fn rejects_invalid_basis_points() {
        let service = LaravelBridgeService::new("test");
        let error = service
            .calculate_totals(CalculateTotalsRequest {
                customer_id: "cust-1001".to_string(),
                discount_bps: Some(10_001),
                tax_bps: None,
                items: vec![OrderLine {
                    sku: "consulting-hour".to_string(),
                    unit_price_cents: 12_500,
                    quantity: 1,
                }],
            })
            .unwrap_err();

        assert_eq!(
            error,
            AppError::InvalidBasisPoints {
                field: "discount_bps",
                value: 10_001
            }
        );
    }

    #[tokio::test]
    async fn persistent_client_remains_usable_while_idle() {
        let server = Arc::new(build_rpc_server());
        let permit = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
        let handler_slots = Arc::new(Semaphore::new(1));
        let (mut client, server_stream) = tokio::io::duplex(4096);
        let task = tokio::spawn(serve_client(
            server_stream,
            "test-client".to_string(),
            server,
            handler_slots,
            Duration::from_millis(10),
            rustdge::DEFAULT_MAX_PAYLOAD_SIZE,
            permit,
        ));

        tokio::time::sleep(Duration::from_millis(30)).await;

        let request = request_frame(
            "App.Ping",
            &PingRequest {
                message: Some("still here".to_string()),
            },
        );
        request.write_to_async(&mut client).await.unwrap();
        let response = tokio::time::timeout(
            Duration::from_secs(1),
            rustdge::read_frame_async(&mut client),
        )
        .await
        .unwrap()
        .unwrap();

        assert!(!response.header.flags.contains(Flags::ERROR));
        let body = response_body(&response, "App.Ping");
        let decoded: PingResponse = Codec::Json.unmarshal(body).unwrap();
        assert_eq!(decoded.message, "still here");

        drop(client);
        tokio::time::timeout(Duration::from_secs(1), task)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn request_timeout_stops_waiting_for_a_blocking_handler() {
        let mut server = RpcServer::new(Codec::Json);
        server.register("App.Slow", |request: PingRequest| {
            std::thread::sleep(Duration::from_millis(200));
            PingResponse {
                ok: true,
                service: "test".to_string(),
                message: request.message.unwrap_or_default(),
            }
        });
        let permit = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
        let handler_slots = Arc::new(Semaphore::new(1));
        let (mut client, server_stream) = tokio::io::duplex(4096);
        let task = tokio::spawn(serve_client(
            server_stream,
            "test-client".to_string(),
            Arc::new(server),
            handler_slots,
            Duration::from_millis(10),
            rustdge::DEFAULT_MAX_PAYLOAD_SIZE,
            permit,
        ));
        let request = request_frame(
            "App.Slow",
            &PingRequest {
                message: Some("too slow".to_string()),
            },
        );

        request.write_to_async(&mut client).await.unwrap();

        tokio::time::timeout(Duration::from_millis(100), task)
            .await
            .expect("connection task should stop at the request deadline")
            .unwrap();
    }

    #[tokio::test]
    async fn request_deadline_starts_after_the_first_frame_byte() {
        let server = Arc::new(build_rpc_server());
        let permit = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
        let handler_slots = Arc::new(Semaphore::new(1));
        let (mut client, server_stream) = tokio::io::duplex(4096);
        let task = tokio::spawn(serve_client(
            server_stream,
            "slow-frame-client".to_string(),
            server,
            handler_slots,
            Duration::from_millis(20),
            rustdge::DEFAULT_MAX_PAYLOAD_SIZE,
            permit,
        ));
        let request = request_frame(
            "App.Ping",
            &PingRequest {
                message: Some("slow frame".to_string()),
            },
        )
        .to_bytes();

        client
            .write_all(&request[..rustdge::BASE_HEADER_LEN])
            .await
            .unwrap();

        tokio::time::timeout(Duration::from_millis(100), task)
            .await
            .expect("partial frame should expire at the active request deadline")
            .unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn timed_out_handlers_keep_the_blocking_capacity_slot() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_by_handler = calls.clone();
        let mut server = RpcServer::new(Codec::Json);
        server.register("App.Slow", move |request: PingRequest| {
            calls_by_handler.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(200));
            PingResponse {
                ok: true,
                service: "test".to_string(),
                message: request.message.unwrap_or_default(),
            }
        });
        let server = Arc::new(server);
        let handler_slots = Arc::new(Semaphore::new(1));

        let first_permit = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
        let (mut first_client, first_stream) = tokio::io::duplex(4096);
        let first_task = tokio::spawn(serve_client(
            first_stream,
            "first-client".to_string(),
            server.clone(),
            handler_slots.clone(),
            Duration::from_millis(30),
            rustdge::DEFAULT_MAX_PAYLOAD_SIZE,
            first_permit,
        ));
        request_frame(
            "App.Slow",
            &PingRequest {
                message: Some("first".to_string()),
            },
        )
        .write_to_async(&mut first_client)
        .await
        .unwrap();

        tokio::time::timeout(Duration::from_millis(50), async {
            while calls.load(Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("first handler should start");
        tokio::time::timeout(Duration::from_millis(100), first_task)
            .await
            .expect("first connection should time out")
            .unwrap();

        let second_permit = Arc::new(Semaphore::new(1)).acquire_owned().await.unwrap();
        let (mut second_client, second_stream) = tokio::io::duplex(4096);
        let second_task = tokio::spawn(serve_client(
            second_stream,
            "second-client".to_string(),
            server,
            handler_slots.clone(),
            Duration::from_millis(30),
            rustdge::DEFAULT_MAX_PAYLOAD_SIZE,
            second_permit,
        ));
        request_frame(
            "App.Slow",
            &PingRequest {
                message: Some("second".to_string()),
            },
        )
        .write_to_async(&mut second_client)
        .await
        .unwrap();

        tokio::time::timeout(Duration::from_millis(100), second_task)
            .await
            .expect("second connection should time out waiting for handler capacity")
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(handler_slots.available_permits(), 0);

        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(handler_slots.available_permits(), 1);
    }

    fn build_rpc_server() -> RpcServer<Codec> {
        let service = Arc::new(LaravelBridgeService::new("test"));
        let mut server = RpcServer::new(Codec::Json);
        LaravelBridgeService::register_rpc(&mut server, service);
        server
    }

    fn request_frame<T>(method: &str, args: &T) -> Frame
    where
        T: Serialize,
    {
        let body = Codec::Json.marshal(args).unwrap();
        let mut payload = Vec::with_capacity(method.len() + body.len());
        payload.extend_from_slice(method.as_bytes());
        payload.extend_from_slice(&body);

        Frame::new(
            VERSION_1,
            Flags::CODEC_JSON,
            vec![1, method.len() as u32],
            payload,
        )
    }

    fn response_body<'a>(response: &'a Frame, method: &str) -> &'a [u8] {
        assert_eq!(response.options, [1, method.len() as u32]);
        assert_eq!(&response.payload[..method.len()], method.as_bytes());
        &response.payload[method.len()..]
    }
}
