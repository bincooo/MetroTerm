//! Strict, bounded SOCKS CONNECT negotiation; names are resolved by the SSH server.
use anyhow::{Result, bail};
use std::net::{Ipv4Addr, Ipv6Addr};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(super) struct Request {
    pub host: String,
    pub port: u16,
    version: u8,
}
impl Request {
    pub async fn reply<S: AsyncWrite + Unpin>(&self, stream: &mut S, success: bool) -> Result<()> {
        if self.version == 4 {
            stream
                .write_all(&[0, if success { 90 } else { 91 }, 0, 0, 0, 0, 0, 0])
                .await?;
        } else {
            stream
                .write_all(&[5, if success { 0 } else { 1 }, 0, 1, 0, 0, 0, 0, 0, 0])
                .await?;
        }
        Ok(())
    }
}
async fn read_cstring<S: AsyncRead + Unpin>(s: &mut S) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    for _ in 0..=255 {
        let b = s.read_u8().await?;
        if b == 0 {
            return Ok(output);
        }
        if output.len() == 255 {
            bail!("SOCKS string too long");
        }
        output.push(b);
    }
    unreachable!()
}
fn hostname(bytes: Vec<u8>) -> Result<String> {
    let s = String::from_utf8(bytes)?;
    if s.is_empty() || s.chars().any(char::is_control) {
        bail!("Invalid SOCKS destination");
    }
    Ok(s)
}
pub(super) async fn negotiate<S: AsyncRead + AsyncWrite + Unpin>(s: &mut S) -> Result<Request> {
    let version = s.read_u8().await?;
    let (host, port) = match version {
        4 => {
            let cmd = s.read_u8().await?;
            let port = s.read_u16().await?;
            let mut ip = [0; 4];
            s.read_exact(&mut ip).await?;
            let _userid = read_cstring(s).await?;
            if cmd != 1 || port == 0 {
                s.write_all(&[0, 91, 0, 0, 0, 0, 0, 0]).await?;
                bail!("Only SOCKS4 CONNECT is supported");
            }
            let host = if ip[0..3] == [0, 0, 0] && ip[3] != 0 {
                hostname(read_cstring(s).await?)?
            } else {
                Ipv4Addr::from(ip).to_string()
            };
            (host, port)
        }
        5 => {
            let count = s.read_u8().await? as usize;
            let mut methods = vec![0; count];
            s.read_exact(&mut methods).await?;
            if !methods.contains(&0) {
                s.write_all(&[5, 255]).await?;
                bail!("SOCKS5 no-auth method not offered");
            }
            s.write_all(&[5, 0]).await?;
            let mut header = [0; 4];
            s.read_exact(&mut header).await?;
            if header[0] != 5 || header[1] != 1 || header[2] != 0 {
                s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                bail!("Only SOCKS5 CONNECT is supported");
            }
            let host = match header[3] {
                1 => {
                    let mut ip = [0; 4];
                    s.read_exact(&mut ip).await?;
                    Ipv4Addr::from(ip).to_string()
                }
                3 => {
                    let len = s.read_u8().await? as usize;
                    let mut host = vec![0; len];
                    s.read_exact(&mut host).await?;
                    hostname(host)?
                }
                4 => {
                    let mut ip = [0; 16];
                    s.read_exact(&mut ip).await?;
                    Ipv6Addr::from(ip).to_string()
                }
                _ => {
                    s.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                    bail!("Unsupported SOCKS address type");
                }
            };
            let port = s.read_u16().await?;
            if port == 0 {
                bail!("Invalid SOCKS destination port");
            }
            (host, port)
        }
        _ => bail!("Unsupported SOCKS version"),
    };
    Ok(Request {
        host,
        port,
        version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn rejects_unsupported_socks5_commands_and_address_types() {
        for (header, code) in [([5, 2, 0, 1], 7), ([5, 1, 0, 42], 8)] {
            let (mut client, mut server) = duplex(512);
            let task = tokio::spawn(async move { negotiate(&mut server).await.is_err() });
            client.write_all(&[5, 1, 0]).await.unwrap();
            let mut method = [0; 2];
            client.read_exact(&mut method).await.unwrap();
            assert_eq!(method, [5, 0]);
            client.write_all(&header).await.unwrap();
            let mut reply = [0; 10];
            client.read_exact(&mut reply).await.unwrap();
            assert_eq!(reply[1], code);
            assert!(task.await.unwrap());
        }
    }
    #[tokio::test]
    async fn socks4_rejects_oversized_user_and_non_connect() {
        let (mut client, mut server) = duplex(1024);
        let task = tokio::spawn(async move { negotiate(&mut server).await.is_err() });
        client
            .write_all(&[4, 1, 0, 80, 127, 0, 0, 1])
            .await
            .unwrap();
        client.write_all(&vec![b'a'; 256]).await.unwrap();
        assert!(task.await.unwrap());
        let (mut client, mut server) = duplex(512);
        let task = tokio::spawn(async move { negotiate(&mut server).await.is_err() });
        client
            .write_all(&[4, 2, 0, 80, 127, 0, 0, 1, 0])
            .await
            .unwrap();
        let mut reply = [0; 8];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], 91);
        assert!(task.await.unwrap());
    }
}
