//! Count bytes as they pass the local TCP socket, including incomplete transfers.
use std::{
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

pub(super) struct Metered<'a, T> {
    pub inner: T,
    pub read: &'a AtomicU64,
    pub written: &'a AtomicU64,
}
impl<T: AsyncRead + Unpin> AsyncRead for Metered<'_, T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Ready(Ok(())) => {
                self.read
                    .fetch_add((buf.filled().len() - before) as u64, Ordering::Relaxed);
                Poll::Ready(Ok(()))
            }
            result => result,
        }
    }
}
impl<T: AsyncWrite + Unpin> AsyncWrite for Metered<'_, T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match Pin::new(&mut self.inner).poll_write(cx, buf) {
            Poll::Ready(Ok(n)) => {
                self.written.fetch_add(n as u64, Ordering::Relaxed);
                Poll::Ready(Ok(n))
            }
            result => result,
        }
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    #[tokio::test]
    async fn counts_live_io_before_stream_is_closed() {
        let (a, mut b) = tokio::io::duplex(128);
        let read = AtomicU64::new(0);
        let written = AtomicU64::new(0);
        let mut a = Metered {
            inner: a,
            read: &read,
            written: &written,
        };
        a.write_all(b"send").await.unwrap();
        assert_eq!(written.load(Ordering::Relaxed), 4);
        let mut input = [0; 4];
        b.read_exact(&mut input).await.unwrap();
        assert_eq!(&input, b"send");
        b.write_all(b"yes").await.unwrap();
        let mut answer = [0; 3];
        a.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"yes");
        assert_eq!(read.load(Ordering::Relaxed), 3);
    }
}
