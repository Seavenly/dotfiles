//! Count actual SSH socket traffic after compression, including handshakes.
//! Only byte totals are retained, aggregated across all servers in this process.
use std::{
    io::{IoSlice, Result},
    pin::Pin,
    sync::atomic::{AtomicU64, Ordering},
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

pub(super) static REX: Counter = Counter::new();
#[cfg(any(target_os = "android", test))]
pub(super) static HQ: Counter = Counter::new();
#[cfg(any(target_os = "android", test))]
pub(super) static UPDATES: Counter = Counter::new();

// Read each cell once so both breakdowns always describe the same bytes,
// even if a download is still in progress during a settings refresh.
pub(super) struct Counter([AtomicU64; 3]);

impl Counter {
    pub(super) const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; 3])
    }

    fn record(&self, n: usize) {
        #[cfg(all(target_os = "android", collie_webview))]
        let metered = crate::android_host::network_metering();
        #[cfg(not(all(target_os = "android", collie_webview)))]
        let metered = None;
        self.add(n, metered);
    }

    fn add(&self, n: usize, metered: Option<bool>) {
        let index = match metered {
            Some(true) => 0,
            Some(false) => 1,
            None => 2,
        };
        self.0[index].fetch_add(n as u64, Ordering::Relaxed);
    }

    #[cfg(test)]
    pub(super) fn total(&self) -> u64 {
        self.0.iter().map(|n| n.load(Ordering::Relaxed)).sum()
    }
}

#[cfg(any(test, all(target_os = "android", collie_webview)))]
fn sample(services: [&Counter; 3]) -> ([u64; 3], [u64; 3]) {
    let mut networks = [0; 3];
    let by_service = services.map(|service| {
        let mut bytes = 0;
        for (total, cell) in networks.iter_mut().zip(&service.0) {
            let n = cell.load(Ordering::Relaxed);
            *total += n;
            bytes += n;
        }
        bytes
    });
    (by_service, networks)
}

#[cfg(all(target_os = "android", collie_webview))]
pub(crate) fn totals() -> ([u64; 3], [u64; 3]) {
    sample([&REX, &HQ, &UPDATES])
}

pub(super) struct Measured<'a, T>(pub T, pub &'a Counter);

impl<T: AsyncRead + Unpin> AsyncRead for Measured<'_, T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<Result<()>> {
        let before = buf.filled().len();
        let result = Pin::new(&mut self.0).poll_read(cx, buf);
        let n = buf.filled().len() - before;
        if n != 0 {
            self.1.record(n);
        }
        result
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Measured<'_, T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize>> {
        let result = Pin::new(&mut self.0).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = result {
            self.1.record(n);
        }
        result
    }

    fn is_write_vectored(&self) -> bool {
        self.0.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[IoSlice<'_>],
    ) -> Poll<Result<usize>> {
        let result = Pin::new(&mut self.0).poll_write_vectored(cx, bufs);
        if let Poll::Ready(Ok(n)) = result {
            self.1.record(n);
        }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn network_switches_preserve_service_totals_without_guessing() {
        let [rex, hq, updates] = [const { Counter::new() }; 3];
        rex.add(300, Some(true));
        rex.add(100, Some(false));
        hq.add(40, None);
        updates.add(500, Some(false));
        updates.add(20, None);
        assert_eq!(
            sample([&rex, &hq, &updates]),
            ([400, 40, 520], [300, 600, 60])
        );
    }

    #[tokio::test]
    async fn counts_only_transferred_bytes_in_both_directions() {
        let total = Counter::new();
        let (socket, mut peer) = tokio::io::duplex(3);
        let mut stream = Measured(socket, &total);
        assert_eq!(stream.write(b"abcdef").await.unwrap(), 3);
        let mut data = [0; 3];
        peer.read_exact(&mut data).await.unwrap();
        assert_eq!(&data, b"abc");
        let parts = [IoSlice::new(b"d"), IoSlice::new(b"efgh")];
        let written = stream.write_vectored(&parts).await.unwrap();
        peer.write_all(b"hi").await.unwrap();
        let mut buf = ReadBuf::new(&mut data);
        buf.put_slice(b"a");
        std::future::poll_fn(|cx| Pin::new(&mut stream).poll_read(cx, &mut buf))
            .await
            .unwrap();
        assert_eq!(buf.filled(), b"ahi");
        drop(peer);
        assert!(stream.write(b"lost").await.is_err());
        assert_eq!(total.total(), 5 + written as u64);
    }
}
