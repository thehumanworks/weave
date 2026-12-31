//! Narrow loopback HTTP/1.1 ingress. One length-delimited POST per connection,
//! no proxies, decompression, cookies, URL tokens, redirects or response data.
use super::{Outcome, Refused, reason};
use anyhow::{Result, ensure};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;
use weave::recovery::delivery::{Delivery, MAX_BODY};
use zeroize::Zeroizing;

const MAX_HEADERS: usize = 8192;
const MAX_CLIENTS: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(3);

pub(super) struct Server {
    socket: TcpListener,
    route: String,
    host: String,
    bearer: Zeroizing<Vec<u8>>,
    connections: Vec<Client>,
}

pub(super) struct Client {
    stream: TcpStream,
    arrival: Instant,
    buffer: Zeroizing<Vec<u8>>,
    used: usize,
}

pub(super) fn secret(stop: &AtomicBool, limit: Duration) -> Result<Zeroizing<Vec<u8>>> {
    let input = io::stdin();
    let start = Instant::now();
    let mut line = Zeroizing::new(vec![0; 130]);
    let mut n = 0;
    while n < line.len() {
        ensure!(
            !stop.load(Ordering::Acquire) && start.elapsed() < limit,
            "webhook bearer read stopped"
        );
        let mut fd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid descriptor entry, bounded wait to observe Ctrl+C.
        match unsafe { libc::poll(&mut fd, 1, 50) } {
            -1 if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => continue,
            -1 => return Err(io::Error::last_os_error().into()),
            0 => continue,
            _ => (),
        }
        ensure!(
            !stop.load(Ordering::Acquire) && start.elapsed() < limit,
            "webhook bearer read stopped"
        );
        let count = rustix::io::read(&input, &mut line[n..])?;
        n += count;
        if count == 0 || line[..n].contains(&b'\n') {
            break;
        }
    }
    if n != 0 && line[n - 1] == b'\n' {
        n -= 1;
        if n != 0 && line[n - 1] == b'\r' {
            n -= 1;
        }
    }
    line.truncate(n);
    ensure!(
        (32..=128).contains(&n)
            && line
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(b)),
        "pipe a private 32–128 character URL-safe bearer on stdin"
    );
    Ok(line)
}

impl Server {
    pub fn bind(port: u16, id: &str, bearer: Zeroizing<Vec<u8>>) -> Result<Self> {
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        socket.set_nonblocking(true)?;
        let host = socket.local_addr()?.to_string();
        Ok(Self {
            socket,
            host,
            route: format!("/hooks/{id}"),
            bearer,
            connections: Vec::new(),
        })
    }

    pub fn url(&self) -> String {
        format!("http://{}{}", self.host, self.route)
    }

    pub fn receive(&mut self) -> Result<Option<(Client, Delivery)>> {
        while self.connections.len() < MAX_CLIENTS {
            match self.socket.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(true)?;
                    self.connections.push(Client {
                        stream,
                        arrival: Instant::now(),
                        buffer: Zeroizing::new(vec![0; MAX_HEADERS + MAX_BODY]),
                        used: 0,
                    })
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionAborted | io::ErrorKind::Interrupted
                    ) =>
                {
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        let mut i = 0;
        while i < self.connections.len() {
            let client = &mut self.connections[i];
            match client.poll(&self.host, &self.route, &self.bearer) {
                Ok(Some(data)) => return Ok(Some((self.connections.remove(i), data))),
                Ok(None) => i += 1,
                Err(status) => self
                    .connections
                    .remove(i)
                    .reply(status, "invalid_request", None),
            }
        }
        Ok(None)
    }
}

type Http<T> = std::result::Result<T, u16>;

impl Client {
    fn poll(&mut self, host: &str, route: &str, bearer: &[u8]) -> Http<Option<Delivery>> {
        if self.arrival.elapsed() >= TIMEOUT {
            return Err(408);
        }
        match self.stream.read(&mut self.buffer[self.used..]) {
            Ok(0) => return Err(400),
            Ok(n) => self.used += n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(None);
            }
            Err(_) => return Err(400),
        }
        parse(&self.buffer[..self.used], host, route, bearer)
    }

    pub fn respond(self, outcome: &Outcome) {
        match outcome {
            Outcome::Accepted(id) => self.reply(202, "", Some(id)),
            Outcome::Declined(Refused::Existing(id)) => self.reply(200, "", Some(id)),
            Outcome::Declined(r) => {
                let status = match r {
                    Refused::Busy => 429,
                    Refused::Conflict => 409,
                    _ => 503,
                };
                self.reply(status, reason(r), None)
            }
            Outcome::Unavailable => self.reply(503, "unavailable", None),
        }
    }

    fn reply(mut self, status: u16, error: &str, id: Option<&str>) {
        let (label, extra) = match status {
            200 => ("OK", ""),
            202 => ("Accepted", ""),
            401 => ("Unauthorized", "WWW-Authenticate: Bearer\r\n"),
            404 => ("Not Found", ""),
            405 => ("Method Not Allowed", "Allow: POST\r\n"),
            408 => ("Request Timeout", ""),
            409 => ("Conflict", ""),
            411 => ("Length Required", ""),
            413 => ("Content Too Large", ""),
            415 => ("Unsupported Media Type", ""),
            417 => ("Expectation Failed", ""),
            429 => ("Too Many Requests", "Retry-After: 1\r\n"),
            431 => ("Request Header Fields Too Large", ""),
            503 => ("Service Unavailable", ""),
            _ => ("Bad Request", ""),
        };
        let body = match id {
            Some(run) => serde_json::json!({"run_id":run}),
            None => serde_json::json!({"error":error}),
        }
        .to_string();
        let response = format!(
            "HTTP/1.1 {status} {label}\r\n{extra}Content-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        // A lost acknowledgement must never revoke or retry a committed job.
        let _ = self.stream.write_all(response.as_bytes());
    }
}

fn parse(bytes: &[u8], host: &str, route: &str, bearer: &[u8]) -> Http<Option<Delivery>> {
    let mut fields = [httparse::EMPTY_HEADER; 48];
    let mut request = httparse::Request::new(&mut fields);
    let header = match request.parse(&bytes[..bytes.len().min(MAX_HEADERS)]) {
        Ok(httparse::Status::Complete(n)) => n,
        Ok(httparse::Status::Partial) if bytes.len() < MAX_HEADERS => return Ok(None),
        Ok(httparse::Status::Partial) | Err(httparse::Error::TooManyHeaders) => return Err(431),
        Err(_) => return Err(400),
    };
    let one = |name: &str| {
        let mut values = request
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case(name));
        let value = values.next().map(|h| h.value);
        if values.next().is_some() {
            return Err(400u16);
        }
        Ok(value)
    };
    if request.version != Some(1) || one("host")? != Some(host.as_bytes()) {
        return Err(400);
    }
    if request.method != Some("POST") {
        return Err(405);
    }
    if request.path != Some(route) {
        return Err(404);
    }
    if one("transfer-encoding")?.is_some() {
        return Err(400);
    }
    if one("expect")?.is_some() {
        return Err(417);
    }
    let authorization = one("authorization")?.ok_or(401u16)?;
    let (scheme, token) = authorization.split_at_checked(7).ok_or(401u16)?;
    if !scheme.eq_ignore_ascii_case(b"Bearer ") || !bool::from(token.ct_eq(bearer)) {
        return Err(401);
    }
    let content = std::str::from_utf8(one("content-type")?.ok_or(415u16)?).map_err(|_| 415u16)?;
    let mut parts = content.split(';');
    if !parts
        .next()
        .unwrap()
        .trim()
        .eq_ignore_ascii_case("application/json")
        || parts.any(|v| !v.trim().eq_ignore_ascii_case("charset=utf-8"))
        || one("content-encoding")?.is_some()
    {
        return Err(415);
    }
    let key = std::str::from_utf8(one("idempotency-key")?.ok_or(400u16)?).map_err(|_| 400u16)?;
    let raw = one("content-length")?.ok_or(411u16)?;
    if !raw.iter().all(u8::is_ascii_digit) {
        return Err(400);
    }
    let len = std::str::from_utf8(raw)
        .ok()
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or(400u16)?;
    if len > MAX_BODY {
        return Err(413);
    }
    let body = &bytes[header..];
    if body.len() < len {
        return Ok(None);
    }
    if body.len() != len {
        return Err(400);
    }
    Delivery::webhook(key, body).map(Some).map_err(|_| 400)
}
