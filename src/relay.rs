#[cfg(feature = "tokio")]
use crate::frame::read_frame_async_with_max_payload_size;
use crate::frame::{DEFAULT_MAX_PAYLOAD_SIZE, Frame, FrameError, read_frame_with_max_payload_size};
#[cfg(feature = "tokio")]
use std::future::Future;
use std::io::{Read, Seek, SeekFrom, Write};

pub trait Relay {
    fn send(&mut self, frame: &Frame) -> Result<(), FrameError>;
    fn receive(&mut self) -> Result<Frame, FrameError>;
    fn close(&mut self) -> Result<(), FrameError>;
}

pub struct SocketRelay<T> {
    transport: Option<T>,
    max_payload_size: usize,
}

impl<T> SocketRelay<T> {
    pub fn new(transport: T) -> Self {
        SocketRelay {
            transport: Some(transport),
            max_payload_size: DEFAULT_MAX_PAYLOAD_SIZE,
        }
    }

    pub fn with_max_payload_size(transport: T, max_payload_size: usize) -> Self {
        SocketRelay {
            transport: Some(transport),
            max_payload_size,
        }
    }

    pub fn into_inner(self) -> Result<T, FrameError> {
        self.transport.ok_or(FrameError::Closed)
    }
}

impl<T: Read + Write> Relay for SocketRelay<T> {
    fn send(&mut self, frame: &Frame) -> Result<(), FrameError> {
        let transport = self.transport.as_mut().ok_or(FrameError::Closed)?;
        frame.write_to(&mut *transport)?;
        transport.flush()?;
        Ok(())
    }

    fn receive(&mut self) -> Result<Frame, FrameError> {
        let transport = self.transport.as_mut().ok_or(FrameError::Closed)?;
        read_frame_with_max_payload_size(transport, self.max_payload_size)
    }

    fn close(&mut self) -> Result<(), FrameError> {
        let Some(mut transport) = self.transport.take() else {
            return Ok(());
        };

        transport.flush()?;
        Ok(())
    }
}

#[cfg(feature = "tokio")]
pub struct AsyncSocketRelay<T> {
    transport: Option<T>,
    max_payload_size: usize,
}

#[cfg(feature = "tokio")]
impl<T> AsyncSocketRelay<T> {
    pub fn new(transport: T) -> Self {
        AsyncSocketRelay {
            transport: Some(transport),
            max_payload_size: DEFAULT_MAX_PAYLOAD_SIZE,
        }
    }

    pub fn with_max_payload_size(transport: T, max_payload_size: usize) -> Self {
        AsyncSocketRelay {
            transport: Some(transport),
            max_payload_size,
        }
    }

    pub fn into_inner(self) -> Result<T, FrameError> {
        self.transport.ok_or(FrameError::Closed)
    }
}

#[cfg(feature = "tokio")]
impl<T> AsyncSocketRelay<T>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    pub async fn send(&mut self, frame: &Frame) -> Result<(), FrameError> {
        use tokio::io::AsyncWriteExt;

        let transport = self.transport.as_mut().ok_or(FrameError::Closed)?;
        frame.write_to_async(&mut *transport).await?;
        transport.flush().await?;
        Ok(())
    }

    pub async fn receive(&mut self) -> Result<Frame, FrameError> {
        let transport = self.transport.as_mut().ok_or(FrameError::Closed)?;
        read_frame_async_with_max_payload_size(transport, self.max_payload_size).await
    }

    pub async fn close(&mut self) -> Result<(), FrameError> {
        use tokio::io::AsyncWriteExt;

        let Some(mut transport) = self.transport.take() else {
            return Ok(());
        };

        transport.flush().await?;
        transport.shutdown().await?;
        Ok(())
    }
}

#[cfg(feature = "tokio")]
pub trait AsyncRelay {
    fn send<'a>(
        &'a mut self,
        frame: &'a Frame,
    ) -> impl Future<Output = Result<(), FrameError>> + Send + 'a;

    fn receive<'a>(&'a mut self) -> impl Future<Output = Result<Frame, FrameError>> + Send + 'a;

    fn close<'a>(&'a mut self) -> impl Future<Output = Result<(), FrameError>> + Send + 'a;
}

#[cfg(feature = "tokio")]
impl<T> AsyncRelay for AsyncSocketRelay<T>
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send,
{
    #[allow(clippy::manual_async_fn)]
    fn send<'a>(
        &'a mut self,
        frame: &'a Frame,
    ) -> impl Future<Output = Result<(), FrameError>> + Send + 'a {
        async move { AsyncSocketRelay::send(self, frame).await }
    }

    #[allow(clippy::manual_async_fn)]
    fn receive<'a>(&'a mut self) -> impl Future<Output = Result<Frame, FrameError>> + Send + 'a {
        async move { AsyncSocketRelay::receive(self).await }
    }

    #[allow(clippy::manual_async_fn)]
    fn close<'a>(&'a mut self) -> impl Future<Output = Result<(), FrameError>> + Send + 'a {
        async move { AsyncSocketRelay::close(self).await }
    }
}

pub struct PipeRelay<R, W> {
    input: Option<R>,
    output: Option<W>,
    max_payload_size: usize,
}

impl<R, W> PipeRelay<R, W> {
    pub fn new(input: R, output: W) -> Self {
        PipeRelay {
            input: Some(input),
            output: Some(output),
            max_payload_size: DEFAULT_MAX_PAYLOAD_SIZE,
        }
    }

    pub fn with_max_payload_size(input: R, output: W, max_payload_size: usize) -> Self {
        PipeRelay {
            input: Some(input),
            output: Some(output),
            max_payload_size,
        }
    }

    pub fn into_inner(self) -> Result<(R, W), FrameError> {
        match (self.input, self.output) {
            (Some(input), Some(output)) => Ok((input, output)),
            _ => Err(FrameError::Closed),
        }
    }
}

impl<R: Read, W: Write> Relay for PipeRelay<R, W> {
    fn send(&mut self, frame: &Frame) -> Result<(), FrameError> {
        let output = self.output.as_mut().ok_or(FrameError::Closed)?;
        frame.write_to(&mut *output)?;
        output.flush()?;
        Ok(())
    }

    fn receive(&mut self) -> Result<Frame, FrameError> {
        let input = self.input.as_mut().ok_or(FrameError::Closed)?;
        read_frame_with_max_payload_size(input, self.max_payload_size)
    }

    fn close(&mut self) -> Result<(), FrameError> {
        self.input.take();

        let Some(mut output) = self.output.take() else {
            return Ok(());
        };

        output.flush()?;
        Ok(())
    }
}

pub struct StreamRelay<T> {
    transport: Option<T>,
    read_position: u64,
    max_payload_size: usize,
}

impl<T> StreamRelay<T> {
    pub fn new(transport: T) -> Self {
        StreamRelay {
            transport: Some(transport),
            read_position: 0,
            max_payload_size: DEFAULT_MAX_PAYLOAD_SIZE,
        }
    }

    pub fn with_max_payload_size(transport: T, max_payload_size: usize) -> Self {
        StreamRelay {
            transport: Some(transport),
            read_position: 0,
            max_payload_size,
        }
    }

    pub fn into_inner(self) -> Result<T, FrameError> {
        self.transport.ok_or(FrameError::Closed)
    }
}

impl<T: Read + Write + Seek> Relay for StreamRelay<T> {
    fn send(&mut self, frame: &Frame) -> Result<(), FrameError> {
        let transport = self.transport.as_mut().ok_or(FrameError::Closed)?;
        transport.seek(SeekFrom::End(0))?;
        frame.write_to(&mut *transport)?;
        transport.flush()?;
        Ok(())
    }

    fn receive(&mut self) -> Result<Frame, FrameError> {
        let transport = self.transport.as_mut().ok_or(FrameError::Closed)?;
        transport.seek(SeekFrom::Start(self.read_position))?;
        let frame = read_frame_with_max_payload_size(&mut *transport, self.max_payload_size)?;
        self.read_position = transport.stream_position()?;
        Ok(frame)
    }

    fn close(&mut self) -> Result<(), FrameError> {
        let Some(mut transport) = self.transport.take() else {
            return Ok(());
        };

        transport.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{Flags, Frame, StreamFlags, VERSION_1};
    use std::io::Cursor;
    use std::net::{TcpListener, TcpStream};
    use std::time::Duration;

    #[test]
    fn it_succeeds_on_loopback_without_manual_rewind() {
        let payload = b"hello";
        let options = [0xAABBCCDD, 0x11223344];
        let frame = Frame::with_stream_flags(
            VERSION_1,
            Flags::ERROR | Flags::CODEC_JSON,
            StreamFlags::STREAM,
            options.to_vec(),
            payload.to_vec(),
        );

        let mut relay = StreamRelay::new(Cursor::new(Vec::new()));
        relay.send(&frame).unwrap();

        let parsed = relay.receive().unwrap();
        assert_eq!(parsed, frame);
        assert_eq!(parsed.header.version, frame.header.version);
        assert_eq!(parsed.header.header_length, frame.header.header_length);
        assert!(parsed.header.flags.contains(Flags::ERROR));
        assert!(parsed.header.flags.contains(Flags::CODEC_JSON));
        assert!(parsed.header.stream_flags.contains(StreamFlags::STREAM));
        assert_eq!(parsed.header.payload_length, frame.header.payload_length);
        assert_eq!(parsed.options, frame.options);
        assert_eq!(parsed.payload, frame.payload);
    }

    #[test]
    fn it_succeeds_with_pipe_relay() {
        let frame = Frame::new(VERSION_1, Flags::CODEC_RAW, vec![1], b"payload".to_vec());
        let input = Cursor::new(frame.to_bytes());
        let output = Cursor::new(Vec::new());

        let mut relay = PipeRelay::new(input, output);
        let parsed = relay.receive().unwrap();
        assert_eq!(parsed, frame);

        relay.send(&frame).unwrap();
        let (_, output) = relay.into_inner().unwrap();
        assert!(!output.into_inner().is_empty());
    }

    #[test]
    fn closing_socket_relay_closes_the_transport() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        let mut relay = SocketRelay::new(client);

        relay.close().unwrap();

        assert!(matches!(
            relay.send(&Frame::empty()),
            Err(FrameError::Closed)
        ));
        let mut byte = [0];
        assert_eq!(peer.read(&mut byte).unwrap(), 0);
        assert!(matches!(relay.into_inner(), Err(FrameError::Closed)));
    }

    #[test]
    fn closing_pipe_relay_disables_both_ends() {
        let input = Cursor::new(Frame::empty().to_bytes());
        let output = Cursor::new(Vec::new());
        let mut relay = PipeRelay::new(input, output);

        relay.close().unwrap();

        assert!(matches!(
            relay.send(&Frame::empty()),
            Err(FrameError::Closed)
        ));
        assert!(matches!(relay.receive(), Err(FrameError::Closed)));
        assert!(matches!(relay.into_inner(), Err(FrameError::Closed)));
    }

    #[test]
    fn closing_stream_relay_makes_transport_unavailable() {
        let mut relay = StreamRelay::new(Cursor::new(Vec::new()));

        relay.close().unwrap();

        assert!(matches!(relay.into_inner(), Err(FrameError::Closed)));
    }

    #[cfg(feature = "tokio")]
    #[tokio::test]
    async fn closing_async_socket_relay_closes_the_transport() {
        use tokio::io::AsyncReadExt;

        let (transport, mut peer) = tokio::io::duplex(64);
        let mut relay = AsyncSocketRelay::new(transport);

        relay.close().await.unwrap();

        assert!(matches!(
            relay.send(&Frame::empty()).await,
            Err(FrameError::Closed)
        ));
        let mut byte = [0];
        assert_eq!(peer.read(&mut byte).await.unwrap(), 0);
        assert!(matches!(relay.into_inner(), Err(FrameError::Closed)));
    }
}
