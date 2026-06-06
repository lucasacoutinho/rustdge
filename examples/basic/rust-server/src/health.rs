use crate::config::{Config, Endpoint};
use std::io;
use std::net::{TcpStream, ToSocketAddrs};
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_millis(500);

pub fn check(config: &Config) -> io::Result<()> {
    match &config.endpoint {
        Endpoint::Tcp(addr) => check_tcp(addr),
        #[cfg(unix)]
        Endpoint::Unix(path) => UnixStream::connect(path).map(|_| ()),
    }
}

fn check_tcp(addr: &str) -> io::Result<()> {
    let addr = connectable_tcp_addr(addr);
    let mut addrs = addr.to_socket_addrs()?;
    let socket_addr = addrs
        .next()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty TCP address"))?;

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
