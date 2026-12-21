use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::str::FromStr;
use std::time::Duration;

use serde::de::DeserializeOwned;

use crate::ExportError;

const TIMEOUT: Duration = Duration::from_secs(10);
const MAX_RESPONSE: usize = 8 * 1024 * 1024;
const MAX_LINE: u64 = 8192;

#[derive(Clone)]
pub struct ApiToken(String);

impl ApiToken {
    pub fn new(value: impl Into<String>) -> Result<Self, ExportError> {
        let value = value.into();
        if value.is_empty()
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._~+/=".contains(&b))
        {
            return Err(ExportError::InvalidCredential);
        }
        Ok(Self(value))
    }

    pub fn from_env(name: &str) -> Result<Self, ExportError> {
        Self::new(std::env::var(name).map_err(|_| ExportError::InvalidCredential)?)
    }

    pub(crate) fn check(&self, bytes: &[u8]) -> Result<(), ExportError> {
        if bytes
            .windows(self.0.len())
            .any(|window| window == self.0.as_bytes())
        {
            return Err(ExportError::InvalidCredential);
        }
        Ok(())
    }
}

impl fmt::Debug for ApiToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ApiToken([redacted])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpEndpoint(SocketAddr);

impl FromStr for HttpEndpoint {
    type Err = ExportError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let authority = value
            .strip_prefix("http://")
            .ok_or(ExportError::InvalidEndpoint)?;
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        let address = if let Some(port) = authority.strip_prefix("localhost:") {
            SocketAddr::new(
                IpAddr::V4(Ipv4Addr::LOCALHOST),
                port.parse().map_err(|_| ExportError::InvalidEndpoint)?,
            )
        } else {
            authority
                .parse::<SocketAddr>()
                .map_err(|_| ExportError::InvalidEndpoint)?
        };
        let local = match address.ip() {
            IpAddr::V4(ip) => ip.is_loopback() || ip.is_private(),
            IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local(),
        };
        if !local || address.port() == 0 {
            return Err(ExportError::InvalidEndpoint);
        }
        Ok(Self(address))
    }
}

impl HttpEndpoint {
    pub(crate) fn is_loopback(&self) -> bool {
        self.0.ip().is_loopback()
    }

    pub(crate) fn identity(&self) -> String {
        self.0.to_string()
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Method {
    Get,
    Post,
    Put,
}

impl Method {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Auth<'a> {
    Immich(&'a ApiToken),
    Google(&'a ApiToken),
}

pub(crate) enum Exchange<T> {
    Ack(T),
    LostAck,
}

pub(crate) struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Response {
    pub fn json<T: DeserializeOwned>(&self) -> Option<T> {
        serde_json::from_slice(&self.body).ok()
    }
}

pub(crate) fn request(
    endpoint: &HttpEndpoint,
    method: Method,
    path: &str,
    auth: Auth<'_>,
    headers: &[(&str, &str)],
    body: &[u8],
) -> Result<Exchange<Response>, ExportError> {
    let mut stream =
        TcpStream::connect_timeout(&endpoint.0, TIMEOUT).map_err(|_| ExportError::Transport)?;
    stream
        .set_read_timeout(Some(TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(TIMEOUT)))
        .map_err(|_| ExportError::Transport)?;
    let (header, prefix, token) = match auth {
        Auth::Immich(token) => ("x-api-key", "", token),
        Auth::Google(token) => ("Authorization", "Bearer ", token),
    };
    let sent = write!(
        stream,
        "{} {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n{header}: {prefix}{}\r\n",
        method.as_str(), endpoint.0, body.len(), token.0,
    )
    .and_then(|()| {
        for (key, value) in headers {
            write!(stream, "{key}: {value}\r\n")?;
        }
        stream.write_all(b"\r\n")?;
        stream.write_all(body)
    });
    if sent.is_err() {
        return Ok(Exchange::LostAck);
    }
    match read_response(BufReader::new(stream)) {
        Ok(response) => Ok(Exchange::Ack(response)),
        Err(_) => Ok(Exchange::LostAck),
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn line(reader: &mut impl BufRead) -> io::Result<String> {
    let mut line = String::new();
    reader.take(MAX_LINE).read_line(&mut line)?;
    if !line.ends_with("\r\n") {
        return Err(invalid());
    }
    line.truncate(line.len() - 2);
    Ok(line)
}

fn read_response(mut reader: impl BufRead) -> io::Result<Response> {
    let status_line = line(&mut reader)?;
    let mut parts = status_line.split_ascii_whitespace();
    if !matches!(parts.next(), Some("HTTP/1.1" | "HTTP/1.0")) {
        return Err(invalid());
    }
    let status: u16 = parts
        .next()
        .and_then(|value| value.parse().ok())
        .ok_or_else(invalid)?;
    if !(200..600).contains(&status) {
        return Err(invalid());
    }
    if (400..600).contains(&status) {
        return Ok(Response {
            status,
            body: Vec::new(),
        });
    }
    let mut content_length = None;
    let mut chunked = false;
    for count in 0..=64 {
        let header = line(&mut reader)?;
        if header.is_empty() {
            break;
        }
        if count == 64 {
            return Err(invalid());
        }
        let (name, value) = header.split_once(':').ok_or_else(invalid)?;
        if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err(invalid());
            }
            content_length = Some(value.trim().parse::<usize>().map_err(|_| invalid())?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            if chunked || !value.trim().eq_ignore_ascii_case("chunked") {
                return Err(invalid());
            }
            chunked = true;
        }
    }
    let mut body = Vec::new();
    match (chunked, content_length) {
        (true, None) => loop {
            let size = line(&mut reader)?;
            let size = usize::from_str_radix(size.split(';').next().ok_or_else(invalid)?, 16)
                .map_err(|_| invalid())?;
            if size == 0 {
                break;
            }
            read_bytes(&mut reader, &mut body, size)?;
            if !line(&mut reader)?.is_empty() {
                return Err(invalid());
            }
        },
        (false, Some(length)) => read_bytes(&mut reader, &mut body, length)?,
        (false, None) if matches!(status, 204 | 304) => {}
        (false, None) => {
            reader
                .take(MAX_RESPONSE as u64 + 1)
                .read_to_end(&mut body)?;
            if body.len() > MAX_RESPONSE {
                return Err(invalid());
            }
        }
        (true, Some(_)) => return Err(invalid()),
    }
    Ok(Response { status, body })
}

fn read_bytes(reader: &mut impl Read, body: &mut Vec<u8>, length: usize) -> io::Result<()> {
    let start = body.len();
    let end = start
        .checked_add(length)
        .filter(|&end| end <= MAX_RESPONSE)
        .ok_or_else(invalid)?;
    body.resize(end, 0);
    reader.read_exact(&mut body[start..])
}

pub(crate) fn percent(value: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}
