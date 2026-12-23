//! WebSocket session transport (ADR 0020).
//!
//! A [`Session`] owns one WebSocket connection and speaks the JSON-RPC 2.0
//! envelope from [`crosstrees-protocol`]: `call` sends a request and awaits
//! the correlated response, `notify` fires and forgets, and requests or
//! notifications arriving from the peer surface through
//! [`Session::next_incoming`].
//!
//! A single driver task owns the socket: frames to the peer travel over an
//! mpsc channel, inbound frames are parsed, responses resolve pending
//! callers, and everything else is queued for the application. When the
//! socket closes, every pending call fails with a connection-closed error —
//! no one ever waits on a response that cannot arrive.
//!
//! TLS and identity challenge-response land on top of this scaffolding in a
//! later step (ADR 0016); this module deliberately keeps transport concerns
//! out of the wire protocol.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use futures::{SinkExt, StreamExt};
use serde::Serialize;
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, Mutex};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_async, connect_async, WebSocketStream};

use crosstrees_protocol::jsonrpc::{
    error_code, Incoming, Notification, Request, RequestId, Response, RpcError,
};

/// Bounds for any socket the WebSocket layer can sit on (plain TCP today;
/// TLS-wrapped streams in a later step).
pub trait WsSocket: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static {}

impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static> WsSocket for T {}

/// Outstanding callers, guarded so "driver died" and "caller registered"
/// can never interleave into a hang: the driver marks `closed` under the
/// same lock it drains with, and `call` checks the flag under the lock it
/// inserts with.
#[derive(Default)]
struct Waiters {
    closed: bool,
    map: HashMap<u64, oneshot::Sender<Response>>,
}

/// A connected peer, speaking JSON-RPC 2.0 over one WebSocket.
#[derive(Clone)]
pub struct Session {
    to_driver: mpsc::UnboundedSender<Message>,
    from_peer: Arc<Mutex<mpsc::UnboundedReceiver<Incoming>>>,
    waiters: Arc<Mutex<Waiters>>,
    next_id: Arc<std::sync::atomic::AtomicU64>,
}

impl Session {
    /// Dial a peer and hand back a session once the WebSocket handshake
    /// completes.
    pub async fn connect(url: &str) -> Result<Self, RpcError> {
        let (ws, _) = connect_async(url).await.map_err(|e| {
            RpcError::new(error_code::INTERNAL_ERROR, format!("connect failed: {e}"))
        })?;
        Ok(Self::from_socket(ws))
    }

    /// Adopt an already-handshaken socket (server side, or TLS-wrapped in a
    /// later step).
    pub fn from_socket<S>(ws: WebSocketStream<S>) -> Self
    where
        S: WsSocket,
    {
        let (outbound_tx, outbound_rx) = mpsc::unbounded_channel::<Message>();
        let (peer_tx, peer_rx) = mpsc::unbounded_channel::<Incoming>();
        let waiters: Arc<Mutex<Waiters>> = Arc::new(Mutex::new(Waiters::default()));
        let next_id = Arc::new(std::sync::atomic::AtomicU64::new(1));

        let driver_waiters = Arc::clone(&waiters);
        tokio::spawn(driver(ws, outbound_rx, peer_tx, driver_waiters));

        Self {
            to_driver: outbound_tx,
            from_peer: Arc::new(Mutex::new(peer_rx)),
            waiters,
            next_id,
        }
    }

    /// Send a request and await its response `result`.
    ///
    /// The call fails if the peer answers with an error, or if the
    /// connection drops before any answer arrives.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self
            .next_id
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut waiters = self.waiters.lock().await;
            if waiters.closed {
                return Err(connection_closed());
            }
            waiters.map.insert(id, tx);
        }
        let request = Request::new(RequestId::Num(id), method, params);
        if self.send_frame_value(&request).is_err() {
            self.waiters.lock().await.map.remove(&id);
            return Err(connection_closed());
        }
        let response = rx.await.map_err(|_| connection_closed())?;
        match response.error {
            Some(error) => Err(error),
            None => Ok(response.result.unwrap_or(Value::Null)),
        }
    }

    /// Send a notification: no response expected or awaited.
    pub fn notify(&self, method: &str, params: Value) -> Result<(), RpcError> {
        let note = Notification::new(method, params);
        self.send_frame_value(&note)
    }

    /// Answer an incoming request with a result.
    pub fn respond(&self, id: RequestId, result: Value) -> Result<(), RpcError> {
        self.send_frame_value(&Response::ok(id, result))
    }

    /// Answer an incoming request with an error.
    pub fn respond_err(&self, id: RequestId, error: RpcError) -> Result<(), RpcError> {
        self.send_frame_value(&Response::err(id, error))
    }

    /// Serialize any envelope value to a text frame and hand it to the driver.
    fn send_frame_value<T: Serialize>(&self, value: &T) -> Result<(), RpcError> {
        let text = serde_json::to_string(value).expect("envelope value is valid JSON");
        self.to_driver
            .send(Message::Text(text.into()))
            .map_err(|_| connection_closed())
    }

    /// Await the next request or notification from the peer.
    ///
    /// Returns `None` once the peer's stream is exhausted (connection
    /// closed with nothing buffered).
    pub async fn next_incoming(&self) -> Option<Incoming> {
        self.from_peer.lock().await.recv().await
    }

    /// Close the session. Pending calls fail; the driver task ends.
    pub fn close(&self) {
        // The driver sees the close frame, answers it, and shuts the socket
        // down, which fails every pending caller.
        let _ = self.to_driver.send(Message::Close(None));
    }
}

/// Accept one peer on a TCP listener.
pub async fn accept(stream: TcpStream) -> Result<(Session, SocketAddr), RpcError> {
    let addr = stream.peer_addr().map_err(|e| {
        RpcError::new(
            error_code::INTERNAL_ERROR,
            format!("peer address unknown: {e}"),
        )
    })?;
    let ws = accept_async(stream)
        .await
        .map_err(|e| RpcError::new(error_code::INTERNAL_ERROR, format!("handshake failed: {e}")))?;
    Ok((Session::from_socket(ws), addr))
}

/// A bound TCP listener awaiting peer connections.
pub struct Listener {
    tcp: TcpListener,
}

impl Listener {
    /// Bind a TCP listener for peer connections.
    pub async fn bind(addr: &str) -> Result<Self, RpcError> {
        let tcp = TcpListener::bind(addr)
            .await
            .map_err(|e| RpcError::new(error_code::INTERNAL_ERROR, format!("bind failed: {e}")))?;
        Ok(Self { tcp })
    }

    /// The bound address (useful with port 0 in tests).
    pub fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.tcp.local_addr()
    }

    /// Wait for the next peer.
    pub async fn accept(&self) -> Result<(Session, SocketAddr), RpcError> {
        let (stream, _) = self.tcp.accept().await.map_err(|e| {
            RpcError::new(error_code::INTERNAL_ERROR, format!("accept failed: {e}"))
        })?;
        accept(stream).await
    }
}

fn connection_closed() -> RpcError {
    RpcError::new(
        error_code::INTERNAL_ERROR,
        "connection closed before a response arrived",
    )
}

/// The driver task: owns the socket, pumps outbound frames, parses inbound
/// ones, and resolves pending callers. When it exits, the socket is gone.
async fn driver<S>(
    mut ws: WebSocketStream<S>,
    mut outbound: mpsc::UnboundedReceiver<Message>,
    peer_tx: mpsc::UnboundedSender<Incoming>,
    waiters: Arc<Mutex<Waiters>>,
) where
    S: WsSocket,
{
    loop {
        // Outbound frames go to the peer; inbound frames are processed, never
        // echoed back (an echo loop would storm the wire forever).
        enum Event {
            Out(Message),
            In(Message),
        }
        let event = tokio::select! {
            biased;
            out = outbound.recv() => match out {
                Some(msg) => Event::Out(msg),
                // The handle side went away: shut the socket down.
                None => break,
            },
            next = ws.next() => match next {
                Some(Ok(Message::Close(_))) | None => break,
                Some(Ok(msg)) => Event::In(msg),
                Some(Err(_)) => break,
            },
        };

        if let Event::Out(frame) = event {
            if ws.send(frame).await.is_err() {
                break;
            }
            continue;
        }

        // Other inbound frames (binary, pings/pongs) are ignored; ADR 0020
        // deliberates text-over-binary.
        if let Event::In(Message::Text(text)) = event {
            match Incoming::parse(&text) {
                Ok(Incoming::Response(response)) => {
                    deliver_response(&waiters, &response).await;
                }
                Ok(incoming @ (Incoming::Request(_) | Incoming::Notification(_))) => {
                    // A dead application reader is not worth killing the
                    // socket over; drop the frame instead.
                    let _ = peer_tx.send(incoming);
                }
                Err(_) => {
                    // Undecodable frames are the peer's bug; JSON-RPC has no
                    // way to answer a frame whose id we cannot trust.
                }
            }
        }
    }

    fail_pending(&waiters).await;
}

async fn deliver_response(waiters: &Mutex<Waiters>, response: &Response) {
    if let RequestId::Num(id) = response.id {
        if let Some(tx) = waiters.lock().await.map.remove(&id) {
            let _ = tx.send(response.clone());
        }
    }
}

/// Mark the session dead and fail everyone still waiting. Under the lock,
/// so no caller can slip in behind the drain and wait forever.
async fn fail_pending(waiters: &Mutex<Waiters>) {
    let mut waiters = waiters.lock().await;
    waiters.closed = true;
    for (_, tx) in waiters.map.drain() {
        let _ = tx.send(Response::err(RequestId::Num(0), connection_closed()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Bind a listener and spawn a task that accepts one peer, returning the
    /// bound address and the join handle.
    async fn spawn_listener() -> (SocketAddr, tokio::task::JoinHandle<(Session, SocketAddr)>) {
        let listener = Listener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move { listener.accept().await.unwrap() });
        (addr, handle)
    }

    #[tokio::test]
    async fn call_round_trips_and_server_sees_the_request() {
        let (addr, accept) = spawn_listener().await;
        let client = Session::connect(&format!("ws://{addr}")).await.unwrap();
        let (server, server_addr) = accept.await.unwrap();
        assert!(server_addr.ip().is_loopback());

        let server_task = tokio::spawn(async move {
            match server.next_incoming().await {
                Some(Incoming::Request(req)) => {
                    assert_eq!(req.method, "hello");
                    assert_eq!(req.params, Some(json!({"node": "box-1"})));
                    server
                        .respond(req.id, json!({"session_id": "s-1"}))
                        .unwrap();
                }
                other => panic!("expected a request, got {other:?}"),
            }
        });

        let result = client
            .call("hello", json!({"node": "box-1"}))
            .await
            .unwrap();
        assert_eq!(result, json!({"session_id": "s-1"}));
        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_calls_are_correlated_by_id() {
        // A server that answers each request with the params echoed back.
        let (addr, accept) = spawn_listener().await;
        let server = tokio::spawn(async move {
            let (srv, _) = accept.await.unwrap();
            while let Some(Incoming::Request(req)) = srv.next_incoming().await {
                srv.respond(req.id, req.params.unwrap_or(Value::Null))
                    .unwrap();
            }
        });

        let client = Session::connect(&format!("ws://{addr}")).await.unwrap();
        let mut results = Vec::new();
        for n in 1..=5u64 {
            let c = client.clone();
            results.push(tokio::spawn(async move {
                c.call("assign", json!({"n": n})).await.unwrap()
            }));
        }
        for (i, handle) in results.into_iter().enumerate() {
            let got = handle.await.unwrap();
            assert_eq!(got, json!({"n": (i + 1) as u64}));
        }
        drop(client);
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;
    }

    #[tokio::test]
    async fn error_responses_surface_with_their_code() {
        let (addr, accept) = spawn_listener().await;
        let server = tokio::spawn(async move {
            let (srv, _) = accept.await.unwrap();
            if let Some(Incoming::Request(req)) = srv.next_incoming().await {
                srv.respond_err(
                    req.id,
                    RpcError::new(error_code::NOT_PAIRED, "node is not on the allowlist"),
                )
                .unwrap();
            }
        });
        let client = Session::connect(&format!("ws://{addr}")).await.unwrap();
        let err = client.call("hello", json!({})).await.unwrap_err();
        assert_eq!(err.code, error_code::NOT_PAIRED);
        assert!(err.message.contains("allowlist"));
        let _ = server.await;
    }

    #[tokio::test]
    async fn notifications_flow_from_server_to_client() {
        let (addr, accept) = spawn_listener().await;
        let server = tokio::spawn(async move {
            let (srv, _) = accept.await.unwrap();
            srv.notify("capabilities.update", json!({"node_id": "n-1"}))
                .unwrap();
            // Hold the session open until the client reads.
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        });
        let client = Session::connect(&format!("ws://{addr}")).await.unwrap();
        match client.next_incoming().await {
            Some(Incoming::Notification(note)) => {
                assert_eq!(note.method, "capabilities.update");
                assert_eq!(note.params, Some(json!({"node_id": "n-1"})));
            }
            other => panic!("expected a notification, got {other:?}"),
        }
        let _ = server.await;
    }

    #[tokio::test]
    async fn dropped_connection_fails_pending_calls() {
        // Connect first (the handshake needs the server's accept), then let
        // the peer vanish without ever answering.
        let (addr, accept) = spawn_listener().await;
        let client = Session::connect(&format!("ws://{addr}")).await.unwrap();
        let server = tokio::spawn(async move {
            let (srv, _) = accept.await.unwrap();
            drop(srv); // close without answering
        });

        let err = client.call("hello", json!({})).await.unwrap_err();
        assert_eq!(err.code, error_code::INTERNAL_ERROR);
        assert!(err.message.contains("closed"), "{}", err.message);
        let _ = server.await;
    }

    #[tokio::test]
    async fn close_ends_the_session_without_panics() {
        let (addr, accept) = spawn_listener().await;
        let server = tokio::spawn(async move {
            let (srv, _) = accept.await.unwrap();
            // Drain until the client closes.
            while srv.next_incoming().await.is_some() {}
        });
        let client = Session::connect(&format!("ws://{addr}")).await.unwrap();
        client
            .notify("heartbeat", json!({"node_id": "n-1", "active_runs": 0}))
            .unwrap();
        client.close();
        let _ = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;
    }
}
