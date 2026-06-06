use crate::app::AppState;
use crate::config::{CodecMode, Config, Endpoint};
use crate::proto::{HelloRequest, HelloResponse};
use crate::rpc::register_methods;
use rustdge::{AsyncSocketRelay, Codec, FrameError, ProtoCodec, RawCodec, RpcServer, ServerError};
use std::io::ErrorKind;
#[cfg(unix)]
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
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
    M: Send + Sync + 'static,
{
    let clients = Arc::new(Semaphore::new(config.max_clients));
    let server = Arc::new(server);

    match config.endpoint {
        Endpoint::Tcp(addr) => {
            run_tcp(
                addr,
                server,
                clients,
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
                config.request_timeout,
                config.max_payload_size,
            )
            .await
        }
    }
}

async fn run_tcp(
    addr: String,
    server: Arc<RpcServer<impl Send + Sync + 'static>>,
    clients: Arc<Semaphore>,
    request_timeout: Duration,
    max_payload_size: usize,
) -> std::io::Result<()> {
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
                    tokio::spawn(async move {
                        serve_client(
                            stream,
                            peer.to_string(),
                            server,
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
    server: Arc<RpcServer<impl Send + Sync + 'static>>,
    clients: Arc<Semaphore>,
    request_timeout: Duration,
    max_payload_size: usize,
) -> std::io::Result<()> {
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

                    tokio::spawn(async move {
                        serve_client(
                            stream,
                            peer,
                            server,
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

async fn serve_client<T>(
    stream: T,
    peer: String,
    server: Arc<RpcServer<impl Send + Sync + 'static>>,
    request_timeout: Duration,
    max_payload_size: usize,
    _permit: OwnedSemaphorePermit,
) where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut relay = AsyncSocketRelay::with_max_payload_size(stream, max_payload_size);

    loop {
        match tokio::time::timeout(request_timeout, server.serve_once_async(&mut relay)).await {
            Ok(Ok(())) => {}
            Ok(Err(ServerError::Frame(FrameError::Io(err)))) if is_disconnect(&err) => break,
            Ok(Err(err)) => {
                eprintln!("client {peer} failed: {err:?}");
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
