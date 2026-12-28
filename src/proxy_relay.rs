use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use base64::Engine as _;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::config::ProxyRelayHandle;
use crate::error::{AppError, AppResult};
use crate::models::{Proxy, ProxyProtocol, RelayDiag};

const INITIAL_READ_TIMEOUT: Duration = Duration::from_secs(15);
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_HTTP_HEADER_BYTES: usize = 64 * 1024;
const MAX_ACTIVE_CONNECTIONS: usize = 256;
const SOCKS5_VERSION: u8 = 0x05;
const SOCKS5_AUTH_NONE: u8 = 0x00;
const SOCKS5_AUTH_USERPASS: u8 = 0x02;
const SOCKS5_AUTH_NO_ACCEPTABLE: u8 = 0xFF;
const SOCKS5_CMD_CONNECT: u8 = 0x01;
const SOCKS5_ATYP_IPV4: u8 = 0x01;
const SOCKS5_ATYP_DOMAIN: u8 = 0x03;
const SOCKS5_ATYP_IPV6: u8 = 0x04;

/// Network target extracted from a local HTTP `CONNECT`, plain HTTP request, or SOCKS5 request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetAddr {
    Domain(String, u16),
    Ip(IpAddr, u16),
}

impl TargetAddr {
    pub fn port(&self) -> u16 {
        match self {
            Self::Domain(_, p) | Self::Ip(_, p) => *p,
        }
    }

    /// Format as `host:port`, bracketing IPv6 addresses as `[addr]:port`.
    pub fn to_authority(&self) -> String {
        match self {
            Self::Domain(host, port) => format!("{host}:{port}"),
            Self::Ip(IpAddr::V4(v4), port) => format!("{v4}:{port}"),
            Self::Ip(IpAddr::V6(v6), port) => format!("[{v6}]:{port}"),
        }
    }

    /// Parse a `host:port` (or `[ipv6]:port`) authority string with a fallback default port.
    pub fn parse_authority(raw: &str, default_port: u16) -> AppResult<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(AppError::BadRequest("empty target authority".to_string()));
        }

        let (host, port) = if let Some(rest) = trimmed.strip_prefix('[') {
            let Some((ipv6_part, tail)) = rest.split_once(']') else {
                return Err(AppError::BadRequest(format!(
                    "malformed IPv6 authority: {trimmed}"
                )));
            };
            let port = if let Some(port_str) = tail.strip_prefix(':') {
                port_str
                    .parse::<u16>()
                    .map_err(|_| AppError::BadRequest(format!("invalid port in {trimmed}")))?
            } else if tail.is_empty() {
                default_port
            } else {
                return Err(AppError::BadRequest(format!(
                    "unexpected suffix in IPv6 authority: {trimmed}"
                )));
            };
            (ipv6_part, port)
        } else if let Some((h, p)) = trimmed.rsplit_once(':') {
            if h.contains(':') {
                // Bare IPv6 address without port.
                (trimmed, default_port)
            } else {
                let port = p
                    .parse::<u16>()
                    .map_err(|_| AppError::BadRequest(format!("invalid port in {trimmed}")))?;
                (h, port)
            }
        } else {
            (trimmed, default_port)
        };

        if host.is_empty() || port == 0 {
            return Err(AppError::BadRequest(format!(
                "invalid target host/port: {trimmed}"
            )));
        }

        if let Ok(ip) = host.parse::<IpAddr>() {
            Ok(Self::Ip(ip, port))
        } else {
            Ok(Self::Domain(host.to_string(), port))
        }
    }
}

/// Per-profile local loopback proxy relay (`127.0.0.1:<ephemeral_port>`).
///
/// Auto-detects SOCKS5 (`0x05`) and HTTP (`CONNECT` + plain HTTP) on the same listener port,
/// injects upstream HTTP `Proxy-Authorization` or performs SOCKS5 RFC 1928/1929 auth,
/// and supports live hot-swapping of the upstream proxy without restarting the browser.
pub struct LocalProxyRelay {
    profile_id: String,
    listen_addr: SocketAddr,
    upstream: Arc<RwLock<Option<Proxy>>>,
    active_connections: Arc<AtomicUsize>,
    shutdown_tx: watch::Sender<bool>,
    accept_task: Mutex<Option<JoinHandle<()>>>,
}

impl LocalProxyRelay {
    /// Start a local proxy relay bound strictly to `127.0.0.1:0` (OS-assigned ephemeral port).
    pub async fn start(profile_id: impl Into<String>, upstream: Option<Proxy>) -> AppResult<Self> {
        let profile_id = profile_id.into();
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).await?;
        let listen_addr = listener.local_addr()?;

        let upstream_state = Arc::new(RwLock::new(upstream));
        let active_connections = Arc::new(AtomicUsize::new(0));
        let (shutdown_tx, shutdown_rx) = watch::channel(false);

        let initial_label = {
            let guard = upstream_state
                .read()
                .map_err(|_| AppError::Internal("proxy relay upstream lock poisoned".into()))?;
            redacted_proxy_label(guard.as_ref())
        };

        info!(
            profile_id = %profile_id,
            listen_port = listen_addr.port(),
            upstream = %initial_label,
            "local proxy relay started"
        );

        let accept_profile_id = profile_id.clone();
        let accept_upstream = Arc::clone(&upstream_state);
        let accept_conns = Arc::clone(&active_connections);
        let conn_semaphore = Arc::new(Semaphore::new(MAX_ACTIVE_CONNECTIONS));
        let mut accept_shutdown = shutdown_rx.clone();

        let accept_task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = wait_for_shutdown(&mut accept_shutdown) => {
                        break;
                    }
                    accept_res = listener.accept() => {
                        match accept_res {
                            Ok((stream, peer_addr)) => {
                                let Ok(permit) = Arc::clone(&conn_semaphore).try_acquire_owned() else {
                                    warn!(
                                        profile_id = %accept_profile_id,
                                        peer = %peer_addr,
                                        limit = MAX_ACTIVE_CONNECTIONS,
                                        "local proxy relay reached max active connections limit; dropping connection"
                                    );
                                    drop(stream);
                                    continue;
                                };
                                let _ = stream.set_nodelay(true);
                                let upstream_ref = Arc::clone(&accept_upstream);
                                let conns_ref = Arc::clone(&accept_conns);
                                let conn_shutdown = shutdown_rx.clone();
                                let mut cancel_shutdown = shutdown_rx.clone();
                                let pid = accept_profile_id.clone();

                                tokio::spawn(async move {
                                    let _permit = permit;
                                    let _guard = ConnectionGuard::new(conns_ref);
                                    tokio::select! {
                                        res = handle_client_connection(
                                            stream,
                                            upstream_ref,
                                            conn_shutdown,
                                        ) => {
                                            if let Err(err) = res {
                                                debug!(
                                                    profile_id = %pid,
                                                    peer = %peer_addr,
                                                    error = %err,
                                                    "relay client connection ended"
                                                );
                                            }
                                        }
                                        _ = wait_for_shutdown(&mut cancel_shutdown) => {
                                            debug!(
                                                profile_id = %pid,
                                                peer = %peer_addr,
                                                "relay client connection cancelled on shutdown"
                                            );
                                        }
                                    }
                                });
                            }
                            Err(err) => {
                                warn!(
                                    profile_id = %accept_profile_id,
                                    error = %err,
                                    "local proxy relay accept error"
                                );
                                tokio::select! {
                                    _ = wait_for_shutdown(&mut accept_shutdown) => break,
                                    _ = tokio::time::sleep(Duration::from_millis(50)) => {}
                                }
                            }
                        }
                    }
                }
            }
            debug!(profile_id = %accept_profile_id, "local proxy relay accept loop stopped");
        });

        Ok(Self {
            profile_id,
            listen_addr,
            upstream: upstream_state,
            active_connections,
            shutdown_tx,
            accept_task: Mutex::new(Some(accept_task)),
        })
    }

    /// Returns the local loopback socket address (`127.0.0.1:<port>`).
    pub fn listen_addr(&self) -> SocketAddr {
        self.listen_addr
    }

    /// Returns the ephemeral TCP port bound on `127.0.0.1`.
    pub fn port(&self) -> u16 {
        self.listen_addr.port()
    }

    /// Returns a snapshot of the current upstream proxy configuration.
    pub fn current_upstream(&self) -> Option<Proxy> {
        self.upstream.read().ok().and_then(|guard| guard.clone())
    }

    /// Returns a credential-safe display string for the current upstream target.
    pub fn redacted_upstream(&self) -> String {
        match self.upstream.read() {
            Ok(guard) => redacted_proxy_label(guard.as_ref()),
            Err(_) => "unknown".to_string(),
        }
    }

    /// Gracefully stop the local proxy relay listener and active tunnels.
    pub fn stop(&self) {
        let _ = self.shutdown_tx.send(true);
        if let Ok(mut task_guard) = self.accept_task.lock() {
            if let Some(handle) = task_guard.take() {
                handle.abort();
            }
        }
        info!(
            profile_id = %self.profile_id,
            listen_port = self.listen_addr.port(),
            "local proxy relay stopped"
        );
    }
}

impl Drop for LocalProxyRelay {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        if let Ok(mut task_guard) = self.accept_task.lock() {
            if let Some(handle) = task_guard.take() {
                handle.abort();
            }
        }
    }
}

impl ProxyRelayHandle for LocalProxyRelay {
    fn listen_port(&self) -> u16 {
        self.listen_addr.port()
    }

    fn upstream_diag(&self) -> RelayDiag {
        let active_connections = self.active_connections.load(Ordering::Relaxed);
        let upstream = self.upstream.read().ok().and_then(|g| g.clone());

        match upstream {
            Some(proxy) => RelayDiag {
                profile_id: self.profile_id.clone(),
                listen_port: self.listen_addr.port(),
                upstream_protocol: proxy.protocol,
                upstream_host: proxy.host.clone(),
                upstream_port: proxy.port,
                has_auth: proxy.has_auth(),
                active_connections,
            },
            None => RelayDiag {
                profile_id: self.profile_id.clone(),
                listen_port: self.listen_addr.port(),
                upstream_protocol: ProxyProtocol::Http,
                upstream_host: "direct".to_string(),
                upstream_port: 0,
                has_auth: false,
                active_connections,
            },
        }
    }

    fn update_upstream(&self, proxy: Option<Proxy>) -> AppResult<()> {
        let label = redacted_proxy_label(proxy.as_ref());
        {
            let mut guard = self
                .upstream
                .write()
                .map_err(|_| AppError::Internal("proxy relay upstream lock poisoned".into()))?;
            *guard = proxy;
        }
        info!(
            profile_id = %self.profile_id,
            listen_port = self.listen_addr.port(),
            upstream = %label,
            "local proxy relay upstream hot-swapped"
        );
        Ok(())
    }

    fn shutdown(&self) {
        self.stop();
    }
}

/// Format an upstream proxy safely without ever exposing passwords.
pub fn redacted_proxy_label(proxy: Option<&Proxy>) -> String {
    match proxy {
        None => "direct".to_string(),
        Some(p) => {
            let host = format_host_port(&p.host, p.port);
            if p.has_auth() {
                format!("{}://***@{host}", p.protocol)
            } else {
                format!("{}://{host}", p.protocol)
            }
        }
    }
}

/// Build an HTTP `Proxy-Authorization: Basic <base64>` header value when upstream has credentials.
pub fn build_http_proxy_auth_header(proxy: &Proxy) -> Option<String> {
    if !proxy.has_auth() {
        return None;
    }
    let user = proxy.username.as_deref().unwrap_or("");
    let pass = proxy.password.as_deref().unwrap_or("");
    let encoded = BASE64_STANDARD.encode(format!("{user}:{pass}"));
    Some(format!("Basic {encoded}"))
}

/// Build a SOCKS5 RFC 1928 client method greeting frame.
pub fn build_socks5_greeting(has_auth: bool) -> Vec<u8> {
    if has_auth {
        vec![SOCKS5_VERSION, 0x02, SOCKS5_AUTH_NONE, SOCKS5_AUTH_USERPASS]
    } else {
        vec![SOCKS5_VERSION, 0x01, SOCKS5_AUTH_NONE]
    }
}

/// Build a SOCKS5 RFC 1929 username/password sub-negotiation frame.
pub fn build_socks5_auth_request(username: &str, password: &str) -> AppResult<Vec<u8>> {
    let user_bytes = username.as_bytes();
    let pass_bytes = password.as_bytes();
    if user_bytes.len() > u8::MAX as usize || pass_bytes.len() > u8::MAX as usize {
        return Err(AppError::BadRequest(
            "SOCKS5 RFC 1929 username and password must each be <= 255 bytes".to_string(),
        ));
    }

    let mut frame = Vec::with_capacity(3 + user_bytes.len() + pass_bytes.len());
    frame.push(0x01); // RFC 1929 sub-negotiation version
    frame.push(user_bytes.len() as u8);
    frame.extend_from_slice(user_bytes);
    frame.push(pass_bytes.len() as u8);
    frame.extend_from_slice(pass_bytes);
    Ok(frame)
}

/// Build a SOCKS5 RFC 1928 CONNECT request frame. Domain targets always use `ATYP = 0x03`
/// so hostnames are resolved remotely by the SOCKS5 proxy with zero local DNS leaks.
pub fn build_socks5_connect_request(target: &TargetAddr) -> AppResult<Vec<u8>> {
    let mut frame = Vec::with_capacity(32);
    frame.push(SOCKS5_VERSION);
    frame.push(SOCKS5_CMD_CONNECT);
    frame.push(0x00); // RSV

    match target {
        TargetAddr::Ip(IpAddr::V4(v4), port) => {
            frame.push(SOCKS5_ATYP_IPV4);
            frame.extend_from_slice(&v4.octets());
            frame.extend_from_slice(&port.to_be_bytes());
        }
        TargetAddr::Ip(IpAddr::V6(v6), port) => {
            frame.push(SOCKS5_ATYP_IPV6);
            frame.extend_from_slice(&v6.octets());
            frame.extend_from_slice(&port.to_be_bytes());
        }
        TargetAddr::Domain(domain, port) => {
            let bytes = domain.as_bytes();
            if bytes.is_empty() || bytes.len() > u8::MAX as usize {
                return Err(AppError::BadRequest(format!(
                    "SOCKS5 domain length out of range (1..=255): {}",
                    bytes.len()
                )));
            }
            frame.push(SOCKS5_ATYP_DOMAIN);
            frame.push(bytes.len() as u8);
            frame.extend_from_slice(bytes);
            frame.extend_from_slice(&port.to_be_bytes());
        }
    }

    Ok(frame)
}

struct ConnectionGuard {
    counter: Arc<AtomicUsize>,
}

impl ConnectionGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self { counter }
    }
}

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.counter.fetch_sub(1, Ordering::Relaxed);
    }
}

fn format_host_port(host: &str, port: u16) -> String {
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    if bare.contains(':') {
        format!("[{bare}]:{port}")
    } else {
        format!("{bare}:{port}")
    }
}

fn snapshot_upstream(lock: &RwLock<Option<Proxy>>) -> Option<Proxy> {
    lock.read().ok().and_then(|guard| guard.clone())
}

async fn wait_for_shutdown(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

async fn handle_client_connection(
    client: TcpStream,
    upstream_lock: Arc<RwLock<Option<Proxy>>>,
    shutdown_rx: watch::Receiver<bool>,
) -> AppResult<()> {
    let mut first_byte = [0u8; 1];
    let peeked = tokio::time::timeout(INITIAL_READ_TIMEOUT, client.peek(&mut first_byte))
        .await
        .map_err(|_| AppError::Internal("client protocol detection timed out".to_string()))??;
    if peeked == 0 {
        return Ok(());
    }

    let upstream = snapshot_upstream(&upstream_lock);

    if first_byte[0] == SOCKS5_VERSION {
        handle_local_socks5(client, upstream, shutdown_rx).await
    } else {
        handle_local_http(client, upstream, shutdown_rx).await
    }
}

// ============================================================================
// Local SOCKS5 Listener Path (RFC 1928)
// ============================================================================

async fn handle_local_socks5(
    mut client: TcpStream,
    upstream: Option<Proxy>,
    shutdown_rx: watch::Receiver<bool>,
) -> AppResult<()> {
    let handshake_deadline = tokio::time::Instant::now() + INITIAL_READ_TIMEOUT;

    let target = tokio::time::timeout_at(handshake_deadline, async {
        // 1. Read client greeting: [VER, NMETHODS, METHODS...]
        let mut header = [0u8; 2];
        client.read_exact(&mut header).await?;

        if header[0] != SOCKS5_VERSION {
            return Err(AppError::BadRequest("invalid local SOCKS5 version".into()));
        }
        let nmethods = usize::from(header[1]);
        let mut methods = vec![0u8; nmethods];
        if nmethods > 0 {
            client.read_exact(&mut methods).await?;
        }

        if !methods.contains(&SOCKS5_AUTH_NONE) {
            let _ = client
                .write_all(&[SOCKS5_VERSION, SOCKS5_AUTH_NO_ACCEPTABLE])
                .await;
            return Err(AppError::BadRequest(
                "local SOCKS5 client does not support NO_AUTH".into(),
            ));
        }
        client
            .write_all(&[SOCKS5_VERSION, SOCKS5_AUTH_NONE])
            .await?;

        // 2. Read client CONNECT request: [VER, CMD, RSV, ATYP, DST.ADDR, DST.PORT]
        let mut req_head = [0u8; 4];
        client.read_exact(&mut req_head).await?;

        if req_head[0] != SOCKS5_VERSION {
            return Err(AppError::BadRequest(
                "invalid local SOCKS5 request version".into(),
            ));
        }

        let cmd = req_head[1];
        let atyp = req_head[3];
        let target = match atyp {
            SOCKS5_ATYP_IPV4 => {
                let mut buf = [0u8; 6];
                client.read_exact(&mut buf).await?;
                let ip = Ipv4Addr::new(buf[0], buf[1], buf[2], buf[3]);
                let port = u16::from_be_bytes([buf[4], buf[5]]);
                TargetAddr::Ip(IpAddr::V4(ip), port)
            }
            SOCKS5_ATYP_IPV6 => {
                let mut buf = [0u8; 18];
                client.read_exact(&mut buf).await?;
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&buf[..16]);
                let ip = Ipv6Addr::from(octets);
                let port = u16::from_be_bytes([buf[16], buf[17]]);
                TargetAddr::Ip(IpAddr::V6(ip), port)
            }
            SOCKS5_ATYP_DOMAIN => {
                let mut len_buf = [0u8; 1];
                client.read_exact(&mut len_buf).await?;
                let len = usize::from(len_buf[0]);
                let mut buf = vec![0u8; len + 2];
                client.read_exact(&mut buf).await?;
                if len == 0 {
                    let _ = send_socks5_reply(&mut client, 0x04).await;
                    return Err(AppError::BadRequest("empty SOCKS5 domain".into()));
                }
                let domain = String::from_utf8(buf[..len].to_vec())
                    .map_err(|_| AppError::BadRequest("invalid UTF-8 SOCKS5 domain".into()))?;
                let port = u16::from_be_bytes([buf[len], buf[len + 1]]);
                TargetAddr::Domain(domain, port)
            }
            other => {
                let _ = send_socks5_reply(&mut client, 0x08).await;
                return Err(AppError::BadRequest(format!(
                    "unsupported SOCKS5 address type: {other:#x}"
                )));
            }
        };

        if cmd != SOCKS5_CMD_CONNECT {
            let _ = send_socks5_reply(&mut client, 0x07).await;
            return Err(AppError::Unsupported(format!(
                "unsupported SOCKS5 command: {cmd:#x}"
            )));
        }

        if target.port() == 0 {
            let _ = send_socks5_reply(&mut client, 0x04).await;
            return Err(AppError::BadRequest(
                "SOCKS5 target port must be > 0".into(),
            ));
        }

        Ok(target)
    })
    .await
    .map_err(|_| AppError::Internal("local SOCKS5 handshake timed out".to_string()))??;

    // 3. Connect to target via upstream (or direct if None).
    let (mut upstream_stream, upstream_leftover) =
        match connect_tunnel_via_upstream(&target, upstream.as_ref()).await {
            Ok(conn) => conn,
            Err(err) => {
                let _ = tokio::time::timeout(
                    INITIAL_READ_TIMEOUT,
                    send_socks5_reply(&mut client, 0x05),
                )
                .await;
                return Err(err);
            }
        };

    // 4. Reply success to browser & start bidirectional relay.
    tokio::time::timeout(INITIAL_READ_TIMEOUT, async {
        send_socks5_reply(&mut client, 0x00).await?;
        if !upstream_leftover.is_empty() {
            client.write_all(&upstream_leftover).await?;
        }
        Ok::<(), AppError>(())
    })
    .await
    .map_err(|_| AppError::Internal("local SOCKS5 reply write timed out".into()))??;

    relay_bidirectional(&mut client, &mut upstream_stream, shutdown_rx).await
}

async fn send_socks5_reply(stream: &mut TcpStream, rep: u8) -> AppResult<()> {
    let reply = [
        SOCKS5_VERSION,
        rep,
        0x00,
        SOCKS5_ATYP_IPV4,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    stream.write_all(&reply).await?;
    stream.flush().await?;
    Ok(())
}

// ============================================================================
// Local HTTP Proxy Listener Path (CONNECT + Plain HTTP)
// ============================================================================

async fn handle_local_http(
    mut client: TcpStream,
    upstream: Option<Proxy>,
    shutdown_rx: watch::Receiver<bool>,
) -> AppResult<()> {
    let (head_bytes, client_leftover) = read_http_head(&mut client).await?;
    let head_str = String::from_utf8_lossy(&head_bytes);

    let mut lines = head_str.split("\r\n");
    let Some(request_line) = lines.next() else {
        return Err(AppError::BadRequest("empty HTTP request".into()));
    };

    let mut req_parts = request_line.split_whitespace();
    let (Some(method), Some(raw_target), Some(version)) =
        (req_parts.next(), req_parts.next(), req_parts.next())
    else {
        let _ = write_http_error(&mut client, "400 Bad Request").await;
        return Err(AppError::BadRequest("malformed HTTP request line".into()));
    };

    let headers: Vec<(&str, &str)> = lines
        .filter(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':').map(|(k, v)| (k.trim(), v.trim())))
        .collect();

    if method.eq_ignore_ascii_case("CONNECT") {
        let target = match TargetAddr::parse_authority(raw_target, 443) {
            Ok(t) => t,
            Err(err) => {
                let _ = write_http_error(&mut client, "400 Bad Request").await;
                return Err(err);
            }
        };

        let (mut upstream_stream, upstream_leftover) =
            match connect_tunnel_via_upstream(&target, upstream.as_ref()).await {
                Ok(conn) => conn,
                Err(err) => {
                    let _ = write_http_error(&mut client, "502 Bad Gateway").await;
                    return Err(err);
                }
            };

        tokio::time::timeout(INITIAL_READ_TIMEOUT, async {
            client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await?;
            client.flush().await?;
            if !upstream_leftover.is_empty() {
                client.write_all(&upstream_leftover).await?;
            }
            Ok::<(), AppError>(())
        })
        .await
        .map_err(|_| AppError::Internal("local HTTP CONNECT response timed out".into()))??;

        if !client_leftover.is_empty() {
            tokio::time::timeout(
                UPSTREAM_CONNECT_TIMEOUT,
                upstream_stream.write_all(&client_leftover),
            )
            .await
            .map_err(|_| AppError::Internal("upstream initial tunnel write timed out".into()))??;
        }

        return relay_bidirectional(&mut client, &mut upstream_stream, shutdown_rx).await;
    }

    // Plain HTTP proxy request (e.g. GET http://example.com/path HTTP/1.1)
    let (target, origin_path) = match parse_plain_http_target(raw_target, &headers) {
        Ok(parsed) => parsed,
        Err(err) => {
            let _ = write_http_error(&mut client, "400 Bad Request").await;
            return Err(err);
        }
    };

    match upstream {
        Some(ref proxy) if matches!(proxy.protocol, ProxyProtocol::Http | ProxyProtocol::Https) => {
            // Forward plain HTTP request to upstream HTTP/HTTPS proxy with injected Proxy-Authorization.
            let mut upstream_stream = match connect_upstream_http_stream(proxy).await {
                Ok(s) => s,
                Err(err) => {
                    let _ = write_http_error(&mut client, "502 Bad Gateway").await;
                    return Err(err);
                }
            };

            let outbound = build_forwarded_http_request(
                method,
                raw_target,
                version,
                &headers,
                build_http_proxy_auth_header(proxy).as_deref(),
                true,
            );
            tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, async {
                upstream_stream.write_all(outbound.as_bytes()).await?;
                if !client_leftover.is_empty() {
                    upstream_stream.write_all(&client_leftover).await?;
                }
                upstream_stream.flush().await?;
                Ok::<(), AppError>(())
            })
            .await
            .map_err(|_| AppError::Internal("upstream HTTP request write timed out".into()))??;

            relay_bidirectional(&mut client, &mut upstream_stream, shutdown_rx).await
        }
        Some(ref proxy) if proxy.protocol == ProxyProtocol::Socks5 => {
            let mut upstream_stream = match socks5_connect(proxy, &target).await {
                Ok(s) => s,
                Err(err) => {
                    let _ = write_http_error(&mut client, "502 Bad Gateway").await;
                    return Err(err);
                }
            };
            let outbound =
                build_forwarded_http_request(method, &origin_path, version, &headers, None, false);
            tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, async {
                upstream_stream.write_all(outbound.as_bytes()).await?;
                if !client_leftover.is_empty() {
                    upstream_stream.write_all(&client_leftover).await?;
                }
                upstream_stream.flush().await?;
                Ok::<(), AppError>(())
            })
            .await
            .map_err(|_| AppError::Internal("upstream SOCKS5 HTTP write timed out".into()))??;

            relay_bidirectional(&mut client, &mut upstream_stream, shutdown_rx).await
        }
        _ => {
            // Direct connection (no upstream proxy).
            let target_addr = target.to_authority();
            let mut upstream_stream = match tokio::time::timeout(
                UPSTREAM_CONNECT_TIMEOUT,
                TcpStream::connect(&target_addr),
            )
            .await
            {
                Ok(Ok(s)) => s,
                Ok(Err(err)) => {
                    let _ = write_http_error(&mut client, "502 Bad Gateway").await;
                    return Err(AppError::Io(err));
                }
                Err(_) => {
                    let _ = write_http_error(&mut client, "504 Gateway Timeout").await;
                    return Err(AppError::Internal("direct target connect timeout".into()));
                }
            };
            let _ = upstream_stream.set_nodelay(true);

            let outbound =
                build_forwarded_http_request(method, &origin_path, version, &headers, None, false);
            tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, async {
                upstream_stream.write_all(outbound.as_bytes()).await?;
                if !client_leftover.is_empty() {
                    upstream_stream.write_all(&client_leftover).await?;
                }
                upstream_stream.flush().await?;
                Ok::<(), AppError>(())
            })
            .await
            .map_err(|_| AppError::Internal("direct HTTP request write timed out".into()))??;

            relay_bidirectional(&mut client, &mut upstream_stream, shutdown_rx).await
        }
    }
}

fn parse_plain_http_target(
    raw_target: &str,
    headers: &[(&str, &str)],
) -> AppResult<(TargetAddr, String)> {
    if raw_target.starts_with("http://") || raw_target.starts_with("https://") {
        let parsed = url::Url::parse(raw_target)
            .map_err(|err| AppError::BadRequest(format!("invalid HTTP proxy URL: {err}")))?;
        let host = parsed
            .host_str()
            .ok_or_else(|| AppError::BadRequest("HTTP proxy URL missing host".into()))?;
        let port = parsed.port_or_known_default().unwrap_or(80);
        let bare_host = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host);
        let target = if let Ok(ip) = bare_host.parse::<IpAddr>() {
            TargetAddr::Ip(ip, port)
        } else {
            TargetAddr::Domain(bare_host.to_string(), port)
        };

        let mut origin_path = parsed.path().to_string();
        if origin_path.is_empty() {
            origin_path.push('/');
        }
        if let Some(query) = parsed.query() {
            origin_path.push('?');
            origin_path.push_str(query);
        }
        Ok((target, origin_path))
    } else {
        let host_header = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("host"))
            .map(|(_, v)| *v)
            .ok_or_else(|| AppError::BadRequest("HTTP request missing Host header".into()))?;
        let target = TargetAddr::parse_authority(host_header, 80)?;
        let origin_path = if raw_target.starts_with('/') {
            raw_target.to_string()
        } else {
            format!("/{raw_target}")
        };
        Ok((target, origin_path))
    }
}

fn build_forwarded_http_request(
    method: &str,
    target: &str,
    version: &str,
    headers: &[(&str, &str)],
    proxy_auth: Option<&str>,
    to_http_proxy: bool,
) -> String {
    let is_upgrade = headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("upgrade"));

    let mut out = String::with_capacity(512);
    out.push_str(method);
    out.push(' ');
    out.push_str(target);
    out.push(' ');
    out.push_str(version);
    out.push_str("\r\n");

    for (name, value) in headers {
        if name.eq_ignore_ascii_case("proxy-authorization") {
            continue;
        }
        if !is_upgrade
            && (name.eq_ignore_ascii_case("connection")
                || name.eq_ignore_ascii_case("proxy-connection"))
        {
            continue;
        }
        if !to_http_proxy && name.eq_ignore_ascii_case("proxy-connection") {
            continue;
        }
        out.push_str(name);
        out.push_str(": ");
        out.push_str(value);
        out.push_str("\r\n");
    }

    if !is_upgrade {
        if to_http_proxy {
            out.push_str("Proxy-Connection: close\r\n");
        }
        out.push_str("Connection: close\r\n");
    }

    if let Some(auth_val) = proxy_auth {
        out.push_str("Proxy-Authorization: ");
        out.push_str(auth_val);
        out.push_str("\r\n");
    }

    out.push_str("\r\n");
    out
}

async fn write_http_error(stream: &mut TcpStream, status: &str) -> AppResult<()> {
    let resp = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    tokio::time::timeout(INITIAL_READ_TIMEOUT, async {
        stream.write_all(resp.as_bytes()).await?;
        stream.flush().await?;
        Ok::<(), std::io::Error>(())
    })
    .await
    .map_err(|_| AppError::Internal("local HTTP error write timed out".into()))??;
    Ok(())
}

// ============================================================================
// Upstream Connection Handlers (HTTP/HTTPS CONNECT, SOCKS5 RFC 1928+1929, Direct)
// ============================================================================

enum UpstreamStream {
    Plain(TcpStream),
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for UpstreamStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for UpstreamStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Plain(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

fn shared_upstream_tls_config() -> AppResult<Arc<rustls::ClientConfig>> {
    static TLS_CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    if let Some(cfg) = TLS_CONFIG.get() {
        return Ok(Arc::clone(cfg));
    }

    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let root_store =
        rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| AppError::Internal(format!("failed to initialize rustls config: {err}")))?
        .with_root_certificates(root_store)
        .with_no_client_auth();
    let cfg_arc = Arc::new(cfg);
    let _ = TLS_CONFIG.set(Arc::clone(&cfg_arc));
    Ok(cfg_arc)
}

async fn connect_upstream_http_stream(proxy: &Proxy) -> AppResult<UpstreamStream> {
    let deadline = tokio::time::Instant::now() + UPSTREAM_CONNECT_TIMEOUT;
    let proxy_addr = format_host_port(&proxy.host, proxy.port);
    let tcp = tokio::time::timeout_at(deadline, TcpStream::connect(&proxy_addr))
        .await
        .map_err(|_| AppError::Internal("upstream HTTP proxy connect timed out".into()))??;
    let _ = tcp.set_nodelay(true);

    if proxy.protocol != ProxyProtocol::Https {
        return Ok(UpstreamStream::Plain(tcp));
    }

    let bare_host = proxy
        .host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&proxy.host);
    let server_name =
        rustls::pki_types::ServerName::try_from(bare_host.to_string()).map_err(|err| {
            AppError::BadRequest(format!(
                "invalid TLS server name for HTTPS proxy '{bare_host}': {err}"
            ))
        })?;
    let connector = tokio_rustls::TlsConnector::from(shared_upstream_tls_config()?);
    let tls_stream = tokio::time::timeout_at(deadline, connector.connect(server_name, tcp))
        .await
        .map_err(|_| AppError::Internal("upstream HTTPS proxy TLS handshake timed out".into()))?
        .map_err(|err| {
            AppError::Internal(format!("upstream HTTPS proxy TLS handshake failed: {err}"))
        })?;

    Ok(UpstreamStream::Tls(Box::new(tls_stream)))
}

async fn connect_tunnel_via_upstream(
    target: &TargetAddr,
    upstream: Option<&Proxy>,
) -> AppResult<(UpstreamStream, Vec<u8>)> {
    match upstream {
        None => {
            let addr = target.to_authority();
            let stream = tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, TcpStream::connect(&addr))
                .await
                .map_err(|_| AppError::Internal("direct TCP connect timed out".into()))??;
            let _ = stream.set_nodelay(true);
            Ok((UpstreamStream::Plain(stream), Vec::new()))
        }
        Some(proxy) => match proxy.protocol {
            ProxyProtocol::Http | ProxyProtocol::Https => {
                http_connect_upstream(proxy, target).await
            }
            ProxyProtocol::Socks5 => {
                let stream = socks5_connect(proxy, target).await?;
                Ok((UpstreamStream::Plain(stream), Vec::new()))
            }
        },
    }
}

async fn http_connect_upstream(
    proxy: &Proxy,
    target: &TargetAddr,
) -> AppResult<(UpstreamStream, Vec<u8>)> {
    let mut stream = connect_upstream_http_stream(proxy).await?;

    let authority = target.to_authority();
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some(auth_val) = build_http_proxy_auth_header(proxy) {
        req.push_str("Proxy-Authorization: ");
        req.push_str(&auth_val);
        req.push_str("\r\n");
    }
    req.push_str("Proxy-Connection: Keep-Alive\r\n\r\n");

    let deadline = tokio::time::Instant::now() + UPSTREAM_CONNECT_TIMEOUT;
    let (head_bytes, leftover) = tokio::time::timeout_at(deadline, async {
        stream.write_all(req.as_bytes()).await?;
        stream.flush().await?;
        read_http_head_until(&mut stream, deadline).await
    })
    .await
    .map_err(|_| AppError::Internal("upstream HTTP CONNECT handshake timed out".into()))??;

    let head_str = String::from_utf8_lossy(&head_bytes);
    let status_line = head_str.split("\r\n").next().unwrap_or("");

    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);

    if !(200..300).contains(&status_code) {
        return Err(AppError::Internal(format!(
            "upstream HTTP proxy rejected CONNECT with status {status_code}"
        )));
    }

    Ok((stream, leftover))
}

/// Establish a TCP tunnel through an upstream SOCKS5 proxy using RFC 1928 + RFC 1929.
/// Domain targets are sent via `ATYP = 0x03` for remote DNS resolution (zero local DNS leaks).
pub async fn socks5_connect(proxy: &Proxy, target: &TargetAddr) -> AppResult<TcpStream> {
    let deadline = tokio::time::Instant::now() + UPSTREAM_CONNECT_TIMEOUT;
    let proxy_addr = format_host_port(&proxy.host, proxy.port);
    let mut stream = tokio::time::timeout_at(deadline, TcpStream::connect(&proxy_addr))
        .await
        .map_err(|_| AppError::Internal("upstream SOCKS5 connect timed out".into()))??;
    let _ = stream.set_nodelay(true);

    tokio::time::timeout_at(
        deadline,
        perform_socks5_handshake(&mut stream, proxy, target),
    )
    .await
    .map_err(|_| AppError::Internal("upstream SOCKS5 handshake timed out".into()))??;

    Ok(stream)
}

async fn perform_socks5_handshake(
    stream: &mut TcpStream,
    proxy: &Proxy,
    target: &TargetAddr,
) -> AppResult<()> {
    // 1. Greeting
    let greeting = build_socks5_greeting(proxy.has_auth());
    stream.write_all(&greeting).await?;
    stream.flush().await?;

    let mut method_resp = [0u8; 2];
    stream.read_exact(&mut method_resp).await?;
    if method_resp[0] != SOCKS5_VERSION {
        return Err(AppError::Internal(format!(
            "upstream SOCKS5 invalid version byte: {:#x}",
            method_resp[0]
        )));
    }

    // 2. Authentication (RFC 1929 if requested)
    match method_resp[1] {
        SOCKS5_AUTH_NONE => {}
        SOCKS5_AUTH_USERPASS => {
            let user = proxy.username.as_deref().unwrap_or("");
            let pass = proxy.password.as_deref().unwrap_or("");
            let auth_req = build_socks5_auth_request(user, pass)?;
            stream.write_all(&auth_req).await?;
            stream.flush().await?;

            let mut auth_resp = [0u8; 2];
            stream.read_exact(&mut auth_resp).await?;
            if auth_resp[1] != 0x00 {
                return Err(AppError::Unauthorized(
                    "upstream SOCKS5 proxy rejected credentials".into(),
                ));
            }
        }
        SOCKS5_AUTH_NO_ACCEPTABLE => {
            return Err(AppError::Unauthorized(
                "upstream SOCKS5 proxy rejected authentication methods".into(),
            ));
        }
        other => {
            return Err(AppError::Internal(format!(
                "upstream SOCKS5 selected unsupported auth method: {other:#x}"
            )));
        }
    }

    // 3. CONNECT request (uses ATYP=0x03 for domains -> zero local DNS leaks)
    let connect_req = build_socks5_connect_request(target)?;
    stream.write_all(&connect_req).await?;
    stream.flush().await?;

    // 4. Read CONNECT reply: [VER, REP, RSV, ATYP, BND.ADDR, BND.PORT]
    let mut rep_head = [0u8; 4];
    stream.read_exact(&mut rep_head).await?;
    if rep_head[0] != SOCKS5_VERSION {
        return Err(AppError::Internal(
            "upstream SOCKS5 reply had invalid version".into(),
        ));
    }
    if rep_head[1] != 0x00 {
        return Err(AppError::Internal(format!(
            "upstream SOCKS5 CONNECT failed with reply code {:#x}",
            rep_head[1]
        )));
    }

    match rep_head[3] {
        SOCKS5_ATYP_IPV4 => {
            let mut drain = [0u8; 6];
            stream.read_exact(&mut drain).await?;
        }
        SOCKS5_ATYP_IPV6 => {
            let mut drain = [0u8; 18];
            stream.read_exact(&mut drain).await?;
        }
        SOCKS5_ATYP_DOMAIN => {
            let mut len_buf = [0u8; 1];
            stream.read_exact(&mut len_buf).await?;
            let mut drain = vec![0u8; usize::from(len_buf[0]) + 2];
            stream.read_exact(&mut drain).await?;
        }
        other => {
            return Err(AppError::Internal(format!(
                "upstream SOCKS5 reply had invalid ATYP: {other:#x}"
            )));
        }
    }

    Ok(())
}

async fn read_http_head<S: AsyncRead + Unpin>(stream: &mut S) -> AppResult<(Vec<u8>, Vec<u8>)> {
    read_http_head_until(stream, tokio::time::Instant::now() + INITIAL_READ_TIMEOUT).await
}

async fn read_http_head_until<S: AsyncRead + Unpin>(
    stream: &mut S,
    deadline: tokio::time::Instant,
) -> AppResult<(Vec<u8>, Vec<u8>)> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];

    loop {
        if let Some(pos) = find_header_end(&buf) {
            let leftover = buf.split_off(pos);
            return Ok((buf, leftover));
        }

        if buf.len() >= MAX_HTTP_HEADER_BYTES {
            return Err(AppError::BadRequest(
                "HTTP header section exceeded 64 KiB limit".into(),
            ));
        }

        let n = tokio::time::timeout_at(deadline, stream.read(&mut chunk))
            .await
            .map_err(|_| AppError::Internal("HTTP header read timed out".into()))??;
        if n == 0 {
            return Err(AppError::BadRequest(
                "connection closed before HTTP headers completed".into(),
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|idx| idx + 4)
}

async fn relay_bidirectional<S: AsyncRead + AsyncWrite + Unpin>(
    client: &mut TcpStream,
    upstream: &mut S,
    mut shutdown_rx: watch::Receiver<bool>,
) -> AppResult<()> {
    if *shutdown_rx.borrow() {
        return Ok(());
    }

    tokio::select! {
        res = tokio::io::copy_bidirectional(client, upstream) => {
            match res {
                Ok(_) => Ok(()),
                Err(err) if is_benign_close(&err) => Ok(()),
                Err(err) => Err(AppError::Io(err)),
            }
        }
        _ = shutdown_rx.changed() => {
            let _ = client.shutdown().await;
            let _ = upstream.shutdown().await;
            Ok(())
        }
    }
}

fn is_benign_close(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::BrokenPipe
            | std::io::ErrorKind::NotConnected
            | std::io::ErrorKind::UnexpectedEof
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{now_rfc3339, ProxyStatus};

    fn make_proxy(
        protocol: ProxyProtocol,
        host: &str,
        port: u16,
        user: Option<&str>,
        pass: Option<&str>,
    ) -> Proxy {
        let now = now_rfc3339();
        Proxy {
            id: "proxy-test".to_string(),
            name: "Test Proxy".to_string(),
            protocol,
            host: host.to_string(),
            port,
            username: user.map(str::to_string),
            password: pass.map(str::to_string),
            status: ProxyStatus::Live,
            exit_ip: None,
            country: None,
            region: None,
            city: None,
            timezone: None,
            latitude: None,
            longitude: None,
            latency_ms: None,
            last_checked_at: None,
            created_at: now.clone(),
            updated_at: now,
        }
    }

    #[test]
    fn socks5_rfc1928_and_rfc1929_framing_uses_remote_domain_atyp() {
        assert_eq!(build_socks5_greeting(false), vec![0x05, 0x01, 0x00]);
        assert_eq!(build_socks5_greeting(true), vec![0x05, 0x02, 0x00, 0x02]);

        let auth = build_socks5_auth_request("alice", "s3cr3t").expect("auth frame");
        assert_eq!(
            auth,
            vec![0x01, 5, b'a', b'l', b'i', b'c', b'e', 6, b's', b'3', b'c', b'r', b'3', b't']
        );

        let target = TargetAddr::Domain("example.com".to_string(), 443);
        let req = build_socks5_connect_request(&target).expect("connect frame");
        assert_eq!(&req[..5], &[0x05, 0x01, 0x00, 0x03, 11]);
        assert_eq!(&req[5..16], b"example.com");
        assert_eq!(&req[16..18], &443u16.to_be_bytes());
    }

    #[test]
    fn redacted_label_never_contains_password() {
        let proxy = make_proxy(
            ProxyProtocol::Socks5,
            "10.0.0.1",
            1080,
            Some("alice"),
            Some("ultra_secret_pw"),
        );
        let label = redacted_proxy_label(Some(&proxy));
        assert!(!label.contains("ultra_secret_pw"));
        assert!(!label.contains("alice"));
        assert_eq!(label, "socks5://***@10.0.0.1:1080");
        assert_eq!(redacted_proxy_label(None), "direct");
    }

    #[tokio::test]
    async fn http_connect_forwards_and_injects_proxy_authorization() {
        // Mock upstream HTTP proxy that validates Proxy-Authorization and echoes bytes.
        let mock_upstream = TcpListener::bind("127.0.0.1:0").await.expect("bind mock");
        let mock_port = mock_upstream.local_addr().expect("addr").port();

        let expected_auth = format!(
            "Proxy-Authorization: Basic {}",
            BASE64_STANDARD.encode("user1:pass1")
        );
        let expected_auth_clone = expected_auth.clone();

        let server_task = tokio::spawn(async move {
            let (mut conn, _) = mock_upstream.accept().await.expect("accept");
            let (head, leftover) = read_http_head(&mut conn).await.expect("read head");
            let head_text = String::from_utf8_lossy(&head);
            assert!(
                head_text.starts_with("CONNECT target.invalid:443 HTTP/1.1"),
                "unexpected request head: {head_text}"
            );
            assert!(
                head_text.contains(&expected_auth_clone),
                "missing injected auth header in: {head_text}"
            );

            conn.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .await
                .expect("write 200");
            if !leftover.is_empty() {
                conn.write_all(&leftover).await.expect("echo leftover");
            }
            let mut buf = [0u8; 16];
            let n = conn.read(&mut buf).await.expect("read tunnel");
            conn.write_all(&buf[..n]).await.expect("echo tunnel");
        });

        let upstream_proxy = make_proxy(
            ProxyProtocol::Http,
            "127.0.0.1",
            mock_port,
            Some("user1"),
            Some("pass1"),
        );
        let relay = LocalProxyRelay::start("prof-1", Some(upstream_proxy))
            .await
            .expect("start relay");

        let mut client = TcpStream::connect(relay.listen_addr())
            .await
            .expect("connect relay");
        client
            .write_all(b"CONNECT target.invalid:443 HTTP/1.1\r\nHost: target.invalid:443\r\n\r\n")
            .await
            .expect("write connect");

        let (resp_head, _) = read_http_head(&mut client).await.expect("read 200");
        assert!(String::from_utf8_lossy(&resp_head).starts_with("HTTP/1.1 200"));

        client.write_all(b"hello-tunnel").await.expect("write data");
        let mut echoed = [0u8; 12];
        client.read_exact(&mut echoed).await.expect("read echo");
        assert_eq!(&echoed, b"hello-tunnel");

        server_task.await.expect("mock upstream finished");
        relay.stop();
    }

    #[tokio::test]
    async fn local_socks5_to_upstream_socks5_rfc1929_and_hotswap() {
        // Mock upstream SOCKS5 server #1 requiring RFC 1929 user/pass auth.
        let mock1 = TcpListener::bind("127.0.0.1:0").await.expect("bind mock1");
        let mock1_port = mock1.local_addr().expect("addr1").port();
        let mock1_task = tokio::spawn(async move {
            let (mut s, _) = mock1.accept().await.expect("accept1");
            // Greeting: expect [0x05, 0x02, 0x00, 0x02]
            let mut g = [0u8; 4];
            s.read_exact(&mut g).await.expect("read greeting");
            assert_eq!(g, [0x05, 0x02, 0x00, 0x02]);
            // Select user/pass (0x02)
            s.write_all(&[0x05, 0x02]).await.expect("sel userpass");

            // RFC 1929 auth
            let mut ver_ulen = [0u8; 2];
            s.read_exact(&mut ver_ulen).await.expect("read ver_ulen");
            assert_eq!(ver_ulen[0], 0x01);
            let mut user = vec![0u8; usize::from(ver_ulen[1])];
            s.read_exact(&mut user).await.expect("read user");
            let mut plen = [0u8; 1];
            s.read_exact(&mut plen).await.expect("read plen");
            let mut pass = vec![0u8; usize::from(plen[0])];
            s.read_exact(&mut pass).await.expect("read pass");
            assert_eq!(user, b"socks_u");
            assert_eq!(pass, b"socks_p");
            s.write_all(&[0x01, 0x00]).await.expect("auth ok");

            // CONNECT request (must arrive with ATYP=0x03 domain!)
            let mut req_head = [0u8; 5];
            s.read_exact(&mut req_head)
                .await
                .expect("read connect head");
            assert_eq!(&req_head[..4], &[0x05, 0x01, 0x00, 0x03]);
            let dlen = usize::from(req_head[4]);
            let mut rest = vec![0u8; dlen + 2];
            s.read_exact(&mut rest).await.expect("read domain+port");
            assert_eq!(&rest[..dlen], b"remote.example");
            assert_eq!(u16::from_be_bytes([rest[dlen], rest[dlen + 1]]), 443);

            // Reply OK
            s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .expect("reply ok");
            s.write_all(b"FROM_UPSTREAM_1").await.expect("send payload");
        });

        // Mock upstream HTTP proxy #2 for hot-swap verification.
        let mock2 = TcpListener::bind("127.0.0.1:0").await.expect("bind mock2");
        let mock2_port = mock2.local_addr().expect("addr2").port();
        let mock2_task = tokio::spawn(async move {
            let (mut s, _) = mock2.accept().await.expect("accept2");
            let (head, _) = read_http_head(&mut s).await.expect("read head2");
            assert!(String::from_utf8_lossy(&head).starts_with("CONNECT swapped.example:8443"));
            s.write_all(b"HTTP/1.1 200 OK\r\n\r\nFROM_UPSTREAM_2")
                .await
                .expect("write2");
        });

        let proxy1 = make_proxy(
            ProxyProtocol::Socks5,
            "127.0.0.1",
            mock1_port,
            Some("socks_u"),
            Some("socks_p"),
        );
        let relay = LocalProxyRelay::start("prof-swap", Some(proxy1))
            .await
            .expect("start relay");

        // 1. Connect via local SOCKS5 to relay -> hits upstream SOCKS5 #1
        {
            let mut c = TcpStream::connect(relay.listen_addr())
                .await
                .expect("connect socks5");
            c.write_all(&[0x05, 0x01, 0x00]).await.expect("greeting");
            let mut r = [0u8; 2];
            c.read_exact(&mut r).await.expect("method resp");
            assert_eq!(r, [0x05, 0x00]);

            let req = build_socks5_connect_request(&TargetAddr::Domain(
                "remote.example".to_string(),
                443,
            ))
            .expect("req");
            c.write_all(&req).await.expect("send req");
            let mut rep = [0u8; 10];
            c.read_exact(&mut rep).await.expect("read rep");
            assert_eq!(rep[1], 0x00);

            let mut payload = [0u8; 15];
            c.read_exact(&mut payload).await.expect("read payload1");
            assert_eq!(&payload, b"FROM_UPSTREAM_1");
        }
        mock1_task.await.expect("mock1 ok");

        // 2. Hot-swap upstream to HTTP proxy #2 WITHOUT restarting relay!
        let proxy2 = make_proxy(ProxyProtocol::Http, "127.0.0.1", mock2_port, None, None);
        relay.update_upstream(Some(proxy2)).expect("hot-swap");
        let diag = relay.upstream_diag();
        assert_eq!(diag.upstream_protocol, ProxyProtocol::Http);
        assert_eq!(diag.upstream_port, mock2_port);
        assert!(!diag.has_auth);

        // 3. New connection on the SAME relay port hits upstream #2!
        {
            let mut c = TcpStream::connect(relay.listen_addr())
                .await
                .expect("connect swapped");
            c.write_all(
                b"CONNECT swapped.example:8443 HTTP/1.1\r\nHost: swapped.example:8443\r\n\r\n",
            )
            .await
            .expect("write connect2");
            let (resp_head, leftover) = read_http_head(&mut c).await.expect("read resp2");
            assert!(String::from_utf8_lossy(&resp_head).starts_with("HTTP/1.1 200"));
            let mut payload = leftover;
            if payload.len() < 15 {
                let mut more = vec![0u8; 15 - payload.len()];
                c.read_exact(&mut more).await.expect("read payload2");
                payload.extend_from_slice(&more);
            }
            assert_eq!(&payload[..15], b"FROM_UPSTREAM_2");
        }
        mock2_task.await.expect("mock2 ok");

        // 4. Clean shutdown closes listener cleanly.
        let addr = relay.listen_addr();
        relay.shutdown();
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert!(TcpStream::connect(addr).await.is_err());
    }

    #[tokio::test]
    async fn direct_mode_handles_plain_http_request_cleanly() {
        let origin = TcpListener::bind("127.0.0.1:0").await.expect("bind origin");
        let origin_port = origin.local_addr().expect("addr").port();

        let origin_task = tokio::spawn(async move {
            let (mut s, _) = origin.accept().await.expect("accept origin");
            let (head, _) = read_http_head(&mut s).await.expect("read origin req");
            let text = String::from_utf8_lossy(&head);
            assert!(
                text.starts_with("GET /hello?ok=1 HTTP/1.1"),
                "expected origin-form request, got: {text}"
            );
            assert!(!text.contains("Proxy-Authorization"));
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\npong")
                .await
                .expect("write origin resp");
        });

        let relay = LocalProxyRelay::start("prof-direct", None)
            .await
            .expect("start direct relay");
        assert_eq!(relay.upstream_diag().upstream_host, "direct");

        let mut client = TcpStream::connect(relay.listen_addr())
            .await
            .expect("connect direct relay");
        let req = format!(
            "GET http://127.0.0.1:{origin_port}/hello?ok=1 HTTP/1.1\r\nHost: 127.0.0.1:{origin_port}\r\nProxy-Authorization: Basic secret\r\n\r\n"
        );
        client.write_all(req.as_bytes()).await.expect("send http");

        let mut resp = Vec::new();
        client.read_to_end(&mut resp).await.expect("read resp");
        let resp_str = String::from_utf8_lossy(&resp);
        assert!(
            resp_str.ends_with("pong"),
            "unexpected response: {resp_str}"
        );

        origin_task.await.expect("origin ok");
        relay.stop();
    }

    #[tokio::test]
    async fn https_upstream_initiates_tls_handshake_instead_of_plaintext_credentials() {
        let mock_tls_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock tls upstream");
        let mock_port = mock_tls_listener.local_addr().expect("addr").port();

        let server_task = tokio::spawn(async move {
            let (mut sock, _) = mock_tls_listener.accept().await.expect("accept");
            let mut first = [0u8; 64];
            let n = sock.read(&mut first).await.expect("read client hello");
            // TLS Handshake record starts with 0x16 (ContentType::Handshake) and version 0x03.
            assert!(n >= 5, "expected TLS ClientHello bytes, got {n} bytes");
            assert_eq!(
                first[0],
                0x16,
                "expected TLS Handshake record (0x16), got plaintext: {:?}",
                String::from_utf8_lossy(&first[..n])
            );
            assert_eq!(first[1], 0x03);
            let wire_text = String::from_utf8_lossy(&first[..n]);
            assert!(!wire_text.contains("CONNECT"));
            assert!(!wire_text.contains("Proxy-Authorization"));
            assert!(!wire_text.contains("super_secret_pw"));
        });

        let https_proxy = make_proxy(
            ProxyProtocol::Https,
            "127.0.0.1",
            mock_port,
            Some("alice"),
            Some("super_secret_pw"),
        );
        let relay = LocalProxyRelay::start("prof-https-tls", Some(https_proxy))
            .await
            .expect("start https relay");

        let mut client = TcpStream::connect(relay.listen_addr())
            .await
            .expect("connect relay");
        client
            .write_all(b"CONNECT target.invalid:443 HTTP/1.1\r\nHost: target.invalid:443\r\n\r\n")
            .await
            .expect("write connect");

        // Upstream closes after validating ClientHello -> relay returns 502 Bad Gateway.
        let (resp_head, _) = read_http_head(&mut client).await.expect("read 502");
        assert!(String::from_utf8_lossy(&resp_head).starts_with("HTTP/1.1 502"));

        server_task
            .await
            .expect("mock tls server validated ClientHello");
        relay.stop();
    }

    #[tokio::test]
    async fn hung_local_socks5_partial_connect_cancels_immediately_on_stop() {
        let relay = LocalProxyRelay::start("prof-hung-socks5", None)
            .await
            .expect("start relay");

        let mut client = TcpStream::connect(relay.listen_addr())
            .await
            .expect("connect relay");
        client
            .write_all(&[SOCKS5_VERSION, 0x01, SOCKS5_AUTH_NONE])
            .await
            .expect("send greeting");
        let mut resp = [0u8; 2];
        client.read_exact(&mut resp).await.expect("read method");
        assert_eq!(resp, [SOCKS5_VERSION, SOCKS5_AUTH_NONE]);

        // Send partial CONNECT header missing the 6 IPv4+port bytes and stall.
        client
            .write_all(&[SOCKS5_VERSION, SOCKS5_CMD_CONNECT, 0x00, SOCKS5_ATYP_IPV4])
            .await
            .expect("send partial connect");
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(relay.upstream_diag().active_connections, 1);

        relay.stop();

        let mut drain = [0u8; 16];
        let closed = tokio::time::timeout(Duration::from_millis(500), client.read(&mut drain))
            .await
            .expect("hung SOCKS5 client must close promptly on relay.stop()")
            .expect("read eof");
        assert_eq!(closed, 0, "expected EOF after relay stop");
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(relay.upstream_diag().active_connections, 0);
    }

    #[tokio::test]
    async fn hung_upstream_http_connect_cancels_immediately_on_stop() {
        let blackhole = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind blackhole");
        let blackhole_port = blackhole.local_addr().expect("addr").port();
        let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
        let _blackhole_task = tokio::spawn(async move {
            let (sock, _) = blackhole.accept().await.expect("accept blackhole");
            let _ = accepted_tx.send(());
            // Hold socket open without replying until test drops task.
            let _keep_open = sock;
            tokio::time::sleep(Duration::from_secs(30)).await;
        });

        let upstream = make_proxy(ProxyProtocol::Http, "127.0.0.1", blackhole_port, None, None);
        let relay = LocalProxyRelay::start("prof-hung-connect", Some(upstream))
            .await
            .expect("start relay");

        let mut client = TcpStream::connect(relay.listen_addr())
            .await
            .expect("connect relay");
        client
            .write_all(b"CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n")
            .await
            .expect("send connect");

        tokio::time::timeout(Duration::from_secs(2), accepted_rx)
            .await
            .expect("blackhole accepted upstream connect")
            .expect("oneshot ok");
        assert_eq!(relay.upstream_diag().active_connections, 1);

        relay.stop();

        let mut drain = [0u8; 16];
        let closed = tokio::time::timeout(Duration::from_millis(500), client.read(&mut drain))
            .await
            .expect("hung CONNECT client must close promptly on relay.stop()")
            .expect("read eof");
        assert_eq!(closed, 0, "expected EOF after relay stop");
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(relay.upstream_diag().active_connections, 0);
    }

    #[tokio::test]
    async fn socks5_rejects_empty_domain_and_zero_port() {
        let relay = LocalProxyRelay::start("prof-socks5-invalid", None)
            .await
            .expect("start relay");

        // 1. Empty domain (len=0)
        {
            let mut c = TcpStream::connect(relay.listen_addr())
                .await
                .expect("connect");
            c.write_all(&[0x05, 0x01, 0x00]).await.expect("greet");
            let mut m = [0u8; 2];
            c.read_exact(&mut m).await.expect("method");
            c.write_all(&[0x05, 0x01, 0x00, 0x03, 0x00, 0x01, 0xBB])
                .await
                .expect("empty domain req");
            let mut rep = [0u8; 10];
            c.read_exact(&mut rep).await.expect("error reply");
            assert_eq!(rep[0], 0x05);
            assert_ne!(rep[1], 0x00);
        }

        // 2. Port 0 on IPv4
        {
            let mut c = TcpStream::connect(relay.listen_addr())
                .await
                .expect("connect");
            c.write_all(&[0x05, 0x01, 0x00]).await.expect("greet");
            let mut m = [0u8; 2];
            c.read_exact(&mut m).await.expect("method");
            c.write_all(&[0x05, 0x01, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                .await
                .expect("zero port req");
            let mut rep = [0u8; 10];
            c.read_exact(&mut rep).await.expect("error reply");
            assert_eq!(rep[0], 0x05);
            assert_ne!(rep[1], 0x00);
        }

        relay.stop();
    }

    #[tokio::test]
    async fn read_http_head_enforces_total_deadline_against_slowloris() {
        let (mut client, mut server) = tokio::io::duplex(256);
        let trickle = tokio::spawn(async move {
            for _ in 0..20 {
                if client.write_all(b"X-Slow: a\r\n").await.is_err() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });

        let deadline = tokio::time::Instant::now() + Duration::from_millis(120);
        let res = read_http_head_until(&mut server, deadline).await;
        assert!(
            res.is_err(),
            "expected slowloris stream to hit total deadline"
        );
        trickle.abort();
    }
}
