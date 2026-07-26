use crate::app::AppState;
use crate::config::{CodecMode, Config, Endpoint};
use crate::proto::{HelloRequest, HelloResponse};
use crate::rpc::register_methods;
use rustdge::{
    AsyncSocketRelay, Codec, FrameError, ProtoCodec, RawCodec, RpcServer, ServerError, WireCodec,
};
use std::io::ErrorKind;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub async fn run(config: Config) -> std::io::Result<()> {
    let app = AppState::demo();

    match config.codec {
        CodecMode::Json => run_server(config, build_app_server(Codec::Json, app)).await,
        CodecMode::MsgPack => run_server(config, build_app_server(Codec::MsgPack, app)).await,
        CodecMode::Proto => run_server(config, build_proto_server()).await,
        CodecMode::Raw => run_server(config, build_raw_server()).await,
    }
}

async fn run_server<M>(config: Config, server: RpcServer<M>) -> std::io::Result<()>
where
    M: WireCodec + Send + Sync + 'static,
{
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

async fn run_tcp<M>(
    addr: String,
    server: Arc<RpcServer<M>>,
    clients: Arc<Semaphore>,
    handler_slots: Arc<Semaphore>,
    request_timeout: Duration,
    max_payload_size: usize,
) -> std::io::Result<()>
where
    M: WireCodec + Send + Sync + 'static,
{
    let listener = TcpListener::bind(&addr).await?;
    let shutdown = tokio::signal::ctrl_c();

    eprintln!("rustdge example server listening on tcp://{addr}");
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
async fn run_unix<M>(
    path: PathBuf,
    server: Arc<RpcServer<M>>,
    clients: Arc<Semaphore>,
    handler_slots: Arc<Semaphore>,
    request_timeout: Duration,
    max_payload_size: usize,
) -> std::io::Result<()>
where
    M: WireCodec + Send + Sync + 'static,
{
    prepare_unix_socket(&path)?;
    let listener = UnixListener::bind(&path)?;
    let shutdown = tokio::signal::ctrl_c();

    eprintln!(
        "rustdge example server listening on unix://{}",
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
fn prepare_unix_socket(path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    remove_unix_socket(path)
}

#[cfg(unix)]
fn remove_unix_socket(path: &Path) -> std::io::Result<()> {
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

async fn serve_client<T, M>(
    stream: T,
    peer: String,
    server: Arc<RpcServer<M>>,
    handler_slots: Arc<Semaphore>,
    request_timeout: Duration,
    max_payload_size: usize,
    _permit: OwnedSemaphorePermit,
) where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    M: WireCodec + Send + Sync + 'static,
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

fn build_app_server(codec: Codec, app: AppState) -> RpcServer<Codec> {
    let mut server = RpcServer::new(codec);
    register_methods(&mut server, app);
    server
}

fn build_proto_server() -> RpcServer<ProtoCodec> {
    let mut server = RpcServer::new(ProtoCodec);
    server.register("Greeter.Hello", |request: HelloRequest| HelloResponse {
        message: format!("Hello, {} from rustdge", request.name),
    });
    server
}

fn build_raw_server() -> RpcServer<RawCodec> {
    let mut server = RpcServer::new(RawCodec);
    server.register("Raw.Echo", |mut request: Vec<u8>| {
        request.extend_from_slice(b" from rustdge");
        request
    });
    server
}

fn is_disconnect(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionReset
            | ErrorKind::BrokenPipe
    )
}
