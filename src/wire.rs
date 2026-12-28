use crate::App;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{net::IpAddr, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
pub type Socket = Box<dyn Stream>;
pub struct Wire {
    pub stream: BufReader<Socket>,
    pub secure: bool,
    pub ip: IpAddr,
}
const IO: Duration = Duration::from_secs(300);
impl Wire {
    pub fn new(tcp: TcpStream, ip: IpAddr) -> Self {
        Self {
            stream: BufReader::new(Box::new(tcp)),
            secure: false,
            ip,
        }
    }
    pub fn auth(&self) -> bool {
        self.secure || self.ip.is_loopback()
    }
    pub fn can_tls(&self, a: &App) -> bool {
        !self.secure && a.tls.read().unwrap().is_some()
    }
    pub fn take(&mut self) -> Result<Socket> {
        ensure!(self.stream.buffer().is_empty(), "unexpected pipelining");
        Ok(std::mem::replace(
            &mut self.stream,
            BufReader::new(Box::new(tokio::io::empty())),
        )
        .into_inner())
    }
    pub async fn upgrade(&mut self, a: &App) -> Result<()> {
        let tls = a.tls.read().unwrap().clone().context("TLS unavailable")?;
        self.stream = BufReader::new(Box::new(
            timeout(Duration::from_secs(20), tls.accept(self.take()?)).await??,
        ));
        self.secure = true;
        Ok(())
    }
    pub async fn line(&mut self, max: usize) -> Result<Option<Vec<u8>>> {
        let mut buf = Vec::new();
        let n = timeout(
            IO,
            (&mut self.stream)
                .take(max as u64 + 1)
                .read_until(b'\n', &mut buf),
        )
        .await??;
        if n == 0 {
            return Ok(None);
        }
        ensure!(
            n <= max && buf.ends_with(b"\n"),
            "line too long or incomplete"
        );
        buf.pop();
        if buf.ends_with(b"\r") {
            buf.pop();
        }
        Ok(Some(buf))
    }
    pub async fn read(&mut self) -> Result<String> {
        let buf = self
            .line(16384)
            .await?
            .ok_or(std::io::ErrorKind::UnexpectedEof)
            .map_err(std::io::Error::from)?;
        Ok(String::from_utf8(buf)?)
    }
    pub async fn write(&mut self, bytes: &[u8]) -> Result<()> {
        timeout(IO, self.stream.write_all(bytes)).await??;
        Ok(())
    }
    pub async fn say(&mut self, s: impl AsRef<str>) -> Result<()> {
        self.write(format!("{}\r\n", s.as_ref()).as_bytes()).await
    }
    pub async fn data(&mut self, bytes: &[u8]) -> Result<()> {
        let mut out = Vec::with_capacity(16384);
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            if line.starts_with(b".") {
                out.push(b'.')
            }
            let l = line.strip_suffix(b"\n").unwrap_or(line);
            out.extend_from_slice(l.strip_suffix(b"\r").unwrap_or(l));
            out.extend_from_slice(b"\r\n");
            if out.len() >= 16384 {
                self.write(&out).await?;
                out.clear()
            }
        }
        out.extend_from_slice(b".\r\n");
        self.write(&out).await
    }
}
pub fn plain(s: &str) -> Option<(String, String)> {
    let v = String::from_utf8(STANDARD.decode(s).ok()?).ok()?;
    let mut parts = v.split('\0');
    let as_user = parts.next()?;
    let user = parts.next()?;
    let pass = parts.next()?;
    (parts.next().is_none() && (as_user.is_empty() || as_user == user))
        .then(|| (user.into(), pass.into()))
}
pub fn split(s: &str) -> (&str, &str) {
    s.trim()
        .split_once(char::is_whitespace)
        .map(|(a, b)| (a, b.trim_start()))
        .unwrap_or((s.trim(), ""))
}
pub async fn serve(app: App, tcp: TcpStream, ip: IpAddr, kind: &str, secure: bool) -> Result<()> {
    tcp.set_nodelay(true)?;
    let mut w = Wire::new(tcp, ip);
    if secure {
        w.upgrade(&app).await?;
    }
    match kind {
        "web" => crate::web::serve(app, w).await,
        "imap" => crate::imap::serve(app, w).await,
        "pop3" => crate::pop::serve(app, w).await,
        _ => crate::smtp::serve(app, w, kind == "submission").await,
    }
}
