//! WebTransport for the game-server connection: the `rbx_wasm_rna_*` imports ("RNA").
//!
//! The glue (`rbx_wasm_rna_connect_js` and friends in `WebClient.js`) wraps the browser's
//! `WebTransport`; we do the same on [`wtransport`] (QUIC + HTTP/3 over rustls) on tokio. The
//! engine only uses **unidirectional** streams and datagrams.
//!
//! Threading: every connection belongs to the engine thread that called `connect`. Network I/O
//! runs on tokio; every result is posted to the owner's [`Queue`], where we touch wasm memory and
//! call back into the engine. The callbacks (`rbx_wasm_rna_on_*`) are embind functions, and the
//! glue always delivers them deferred and in order (its `pendingCallbacks` FIFO), so we always
//! post them too.
//!
//! Receive ring (all addresses from `connect`): `slot_count` slots of `slot_size` bytes at
//! `data`, a producer counter at `head` and a consumer counter at `tail` (both u32, accessed
//! atomically). The host writes a slot only if `head - tail < slot_count`, bumps `head`, then
//! reports `on_receive_ring_slot(id, kind, stream, slot, len)` (kind 0 = stream, 1 = datagram).
//! A stream chunk larger than a slot is fed slot by slot: after each slot the stream waits for
//! `receive_ring_consumed_js` before writing more. A datagram that does not fit is dropped.
//!
//! Incoming unidirectional streams get ids 3, 7, 11, ... (server-initiated uni ids) and start
//! paused until the engine calls `resume_stream_read_js`. Outgoing stream ids come from the
//! engine (`open_stream_js`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use tokio::sync::mpsc;
use wasmtime::Store;
use wtransport::endpoint::ConnectOptions;
use wtransport::error::{ConnectionError, StreamReadError};
use wtransport::tls::Sha256Digest;
use wtransport::{ClientConfig, Connection, Endpoint, RecvStream, VarInt};

use crate::embind::{self, Arg};
use crate::imp;
use crate::imports::Reg;
use crate::net::{PAGE_ORIGIN, USER_AGENT, redact_url};
use crate::runtime::{Ctx, Queue, Runtime, handle_call};

/// Receive kinds in the ring.
const KIND_STREAM: u32 = 0;
const KIND_DATAGRAM: u32 = 1;
/// Largest chunk one stream read returns.
const READ_CHUNK: usize = 64 * 1024;
/// First HTTP/3 error code of the WebTransport application range (draft-ietf-webtrans-http3).
const WT_ERROR_FIRST: u64 = 0x52e4_a40f_a8db;

/// All connections (the glue's `__rbxWasmRna.conns`) and the probe result.
#[derive(Debug, Default)]
pub struct Rna {
    conns: Mutex<HashMap<u32, Arc<Conn>>>,
    probe: Arc<Mutex<Option<&'static str>>>,
}

impl Rna {
    fn find(&self, id: u32) -> Option<Arc<Conn>> {
        Runtime::lock(&self.conns).get(&id).cloned()
    }

    fn is_current(&self, conn: &Arc<Conn>) -> bool {
        Runtime::lock(&self.conns)
            .get(&conn.id)
            .is_some_and(|c| Arc::ptr_eq(c, conn))
    }

    /// Remove `conn` if it is still the registered connection for its id.
    fn remove(&self, conn: &Arc<Conn>) {
        let mut m = Runtime::lock(&self.conns);
        if m.get(&conn.id).is_some_and(|c| Arc::ptr_eq(c, conn)) {
            m.remove(&conn.id);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Ring {
    data: u32,
    head: u32,
    tail: u32,
    slot_size: u32,
    slot_count: u32,
}

/// Commands for a connection's session task.
enum Cmd {
    OpenStream(u32, mpsc::UnboundedReceiver<SendCmd>),
    Datagram(Vec<u8>, i32, i32),
    Close,
}

enum SendCmd {
    Write(Vec<u8>),
    Finish,
}

enum ReadCmd {
    Read,
    Stop,
}

/// Per incoming stream read state (the glue keeps the same flags on its stream objects).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug)]
struct RecvState {
    reader: mpsc::UnboundedSender<ReadCmd>,
    paused: bool,
    cancelled: bool,
    read_in_flight: bool,
    pending: Option<(Vec<u8>, usize)>,
    awaiting_consumption: bool,
}

#[derive(Debug)]
struct SendState {
    tx: mpsc::UnboundedSender<SendCmd>,
    write_closed: bool,
}

#[derive(Debug, Default)]
struct Streams {
    recv: HashMap<u32, RecvState>,
    send: HashMap<u32, SendState>,
}

/// One connection (the glue's per-connection object `B`).
struct Conn {
    id: u32,
    queue: Arc<Queue>,
    ring: Ring,
    /// Report stream error codes and ignore session-level stream errors (`connect` arg 10).
    stream_error_codes: bool,
    /// `fixConnOwnership` (arg 11): a replaced connection goes quiet.
    fix_ownership: bool,
    /// Pending `on_handshake` report (arg 13); cleared once reported.
    report_handshake: AtomicBool,
    /// `getStats` interval in ms (arg 14), 0 = off.
    stats_ms: u32,
    closed: AtomicBool,
    dropped_datagrams: AtomicU32,
    streams: Mutex<Streams>,
    cmd: mpsc::UnboundedSender<Cmd>,
}

impl std::fmt::Debug for Conn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Conn")
            .field("id", &self.id)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

impl Conn {
    /// The glue's `isActive()`.
    fn active(self: &Arc<Self>, rna: &Rna) -> bool {
        !self.closed.load(Ordering::SeqCst) && (!self.fix_ownership || rna.is_current(self))
    }

    /// Run `f` on the owner thread.
    fn post(
        self: &Arc<Self>,
        f: impl FnOnce(&mut Store<Ctx>, &Arc<Self>) -> wasmtime::Result<()> + Send + 'static,
    ) {
        let c = self.clone();
        self.queue.post(Box::new(move |store| f(store, &c)));
    }

    /// Queue an engine callback (the glue's `queueDeferredCallback`).
    fn emit(&self, name: &'static str, args: Vec<Arg>) {
        self.queue
            .post(Box::new(move |store| callback(store, name, &args)));
    }

    /// The glue's `reportHandshake`: at most once per connection, if the engine asked for it.
    fn report_handshake(
        &self,
        completed: bool,
        has_error: bool,
        error: Option<(&str, &str)>,
        close_code: f64,
    ) {
        if !self.report_handshake.swap(false, Ordering::SeqCst) {
            return;
        }
        let (name, source) = error.unwrap_or(("", ""));
        self.emit(
            "rbx_wasm_rna_on_handshake",
            vec![
                Arg::Int(self.id.into()),
                Arg::Bool(completed),
                Arg::Bool(has_error),
                Arg::Str(name.into()),
                Arg::Str(source.into()),
                Arg::F64(-1.0),
                Arg::F64(close_code),
            ],
        );
    }

    /// The glue's `tryWriteReceiveRingSlot`: copy up to one slot of `data` into the ring.
    /// Returns the bytes written (0 = ring full or connection gone).
    fn try_write_ring(
        self: &Arc<Self>,
        rt: &Runtime,
        kind: u32,
        stream: u32,
        data: &[u8],
    ) -> wasmtime::Result<usize> {
        if self.fix_ownership && !self.active(&rt.rna) {
            return Ok(0);
        }
        let r = self.ring;
        let mem = rt.mem;
        let head = mem.atomic_load_u32(r.head)?;
        let tail = mem.atomic_load_u32(r.tail)?;
        if r.slot_count == 0 || head.wrapping_sub(tail) >= r.slot_count {
            return Ok(0);
        }
        let n = data.len().min(r.slot_size as usize);
        let slot = head % r.slot_count;
        mem.write_bytes(r.data + slot * r.slot_size, &data[..n])?;
        mem.atomic_store_u32(r.head, head.wrapping_add(1))?;
        self.emit(
            "rbx_wasm_rna_on_receive_ring_slot",
            vec![
                Arg::Int(self.id.into()),
                Arg::Int(kind.into()),
                Arg::Int(stream.into()),
                Arg::Int(slot.into()),
                Arg::Int(n as i64),
            ],
        );
        Ok(n)
    }

    /// The glue's `le()`: feed a stream's pending chunk into the ring, or start the next read.
    fn pump(self: &Arc<Self>, rt: &Runtime, sid: u32) -> wasmtime::Result<()> {
        let active = self.active(&rt.rna);
        let mut streams = Runtime::lock(&self.streams);
        let Some(s) = streams.recv.get_mut(&sid) else {
            return Ok(());
        };
        if !active || s.cancelled || s.paused || s.read_in_flight || s.awaiting_consumption {
            return Ok(());
        }
        if let Some((buf, off)) = &mut s.pending {
            let n = self.try_write_ring(rt, KIND_STREAM, sid, &buf[*off..])?;
            if n > 0 {
                *off += n;
                s.awaiting_consumption = true;
            }
            return Ok(());
        }
        s.read_in_flight = true;
        let _ = s.reader.send(ReadCmd::Read);
        Ok(())
    }

    /// The glue's `onReceiveRingConsumed`.
    fn on_consumed(self: &Arc<Self>, rt: &Runtime, kind: u32, sid: u32) -> wasmtime::Result<()> {
        if kind == KIND_STREAM {
            {
                let mut streams = Runtime::lock(&self.streams);
                if let Some(s) = streams.recv.get_mut(&sid) {
                    s.awaiting_consumption = false;
                    if s.pending.as_ref().is_some_and(|(b, off)| *off >= b.len()) {
                        s.pending = None;
                    }
                }
            }
            self.pump(rt, sid)?;
        }
        let waiting: Vec<u32> = Runtime::lock(&self.streams)
            .recv
            .iter()
            .filter(|(_, s)| s.pending.is_some() && !s.awaiting_consumption)
            .map(|(id, _)| *id)
            .collect();
        for id in waiting {
            self.pump(rt, id)?;
        }
        Ok(())
    }

    /// A stream read finished (the tail of the glue's `fn()`).
    fn on_read(
        self: &Arc<Self>,
        rt: &Runtime,
        sid: u32,
        res: Result<Option<Vec<u8>>, StreamReadError>,
    ) -> wasmtime::Result<()> {
        let active = self.active(&rt.rna);
        {
            let mut streams = Runtime::lock(&self.streams);
            let Some(s) = streams.recv.get_mut(&sid) else {
                return Ok(());
            };
            s.read_in_flight = false;
            if !active || s.cancelled {
                return Ok(());
            }
            match res {
                Ok(None) => {
                    drop(streams);
                    self.emit(
                        "rbx_wasm_rna_on_stream_fin",
                        vec![Arg::Int(self.id.into()), Arg::Int(sid.into())],
                    );
                    return Ok(());
                }
                Ok(Some(data)) => {
                    s.pending = (!data.is_empty()).then_some((data, 0));
                }
                Err(e) => {
                    drop(streams);
                    tracing::warn!(
                        "[WASM-RNA] stream read failed id={} streamId={sid}: {e}",
                        self.id
                    );
                    let session = matches!(e, StreamReadError::NotConnected);
                    if self.stream_error_codes && session {
                        return Ok(());
                    }
                    let code = match e {
                        StreamReadError::Reset(c) if self.stream_error_codes => {
                            wt_error_code(c.into_inner()).unwrap_or(0)
                        }
                        _ => 0,
                    };
                    self.emit(
                        "rbx_wasm_rna_on_stream_error",
                        vec![
                            Arg::Int(self.id.into()),
                            Arg::Int(sid.into()),
                            Arg::Int(code.into()),
                        ],
                    );
                    return Ok(());
                }
            }
        }
        self.pump(rt, sid)
    }

    /// A send stream failed to open or write (the glue's `failWrite` / write `.catch`).
    fn on_write_failed(self: &Arc<Self>, rt: &Runtime, sid: u32, err: &str) {
        if self.fix_ownership {
            if !self.active(&rt.rna) {
                return;
            }
            let mut streams = Runtime::lock(&self.streams);
            match streams.send.get_mut(&sid) {
                Some(s) if !s.write_closed => s.write_closed = true,
                _ => return,
            }
        }
        tracing::warn!(
            "[WASM-RNA] send stream failed id={} streamId={sid}: {err}",
            self.id
        );
        self.emit(
            "rbx_wasm_rna_on_stream_write_error",
            vec![Arg::Int(self.id.into()), Arg::Int(sid.into())],
        );
    }
}

/// Call engine callback `name`, logging (not propagating) failures like the glue's drain loop.
fn callback(store: &mut Store<Ctx>, name: &str, args: &[Arg]) -> wasmtime::Result<()> {
    let r = embind::call(store, name, args);
    match handle_call(store, name, r) {
        Ok(_) => Ok(()),
        Err(e) if store.data().rt.exiting.load(Ordering::SeqCst) => Err(e),
        Err(e) => {
            tracing::error!("[WASM-RNA] deferred callback {name} failed: {e:?}");
            Ok(())
        }
    }
}

/// Map an HTTP/3 stream error code back to the WebTransport application code.
fn wt_error_code(h3: u64) -> Option<u32> {
    let d = h3.checked_sub(WT_ERROR_FIRST)?;
    if d % 0x1f == 0x1e {
        return None; // reserved (GREASE) code point
    }
    u32::try_from(d - d / 0x1f).ok()
}

/// The glue's `mr()`: classify a session close reason. `None` = no serialized reason.
fn reason_class(reason: &[u8]) -> Option<u32> {
    if let Some(hex) = reason.strip_prefix(b"RBX1:") {
        let ok = hex.len() == 8 && hex.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        return Some(if ok {
            std::str::from_utf8(hex)
                .ok()
                .and_then(|s| u32::from_str_radix(s, 16).ok())
                .unwrap_or(0)
        } else {
            0
        });
    }
    if reason.len() < 8 {
        return None;
    }
    if reason[..4].iter().any(|b| *b > 127) {
        return Some(0);
    }
    Some(u32::from_be_bytes([
        reason[0], reason[1], reason[2], reason[3],
    ]))
}

fn client_config(hashes: Vec<Sha256Digest>) -> wasmtime::Result<ClientConfig> {
    let b = ClientConfig::builder().with_bind_default();
    let b = if hashes.is_empty() {
        b.with_native_certs()
    } else {
        b.with_server_certificate_hashes(hashes)
    };
    Ok(b.max_idle_timeout(Some(Duration::from_secs(30)))?
        .keep_alive_interval(Some(Duration::from_secs(5)))
        .build())
}

async fn open(
    url: &str,
    hashes: Vec<Sha256Digest>,
) -> wasmtime::Result<(
    Endpoint<wtransport::endpoint::endpoint_side::Client>,
    Connection,
)> {
    let endpoint = Endpoint::client(client_config(hashes)?)?;
    let opts = ConnectOptions::builder(url)
        .add_header("origin", PAGE_ORIGIN)
        .add_header("user-agent", USER_AGENT)
        .build();
    let conn = endpoint.connect(opts).await?;
    Ok((endpoint, conn))
}

/// A connection's lifetime on tokio: connect, then serve commands until closed.
async fn session(
    conn: Arc<Conn>,
    url: String,
    hashes: Vec<Sha256Digest>,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
) {
    let connecting = open(&url, hashes);
    tokio::pin!(connecting);
    let mut backlog = Vec::new();
    let opened = loop {
        tokio::select! {
            r = &mut connecting => break r,
            c = cmds.recv() => match c {
                None | Some(Cmd::Close) => return,
                Some(c) => backlog.push(c),
            },
        }
    };
    let (_endpoint, wt) = match opened {
        Ok(v) => v,
        Err(e) => {
            let msg = format!("{e:#}");
            tracing::warn!(
                "[WASM-RNA] connect id={} to {} failed: {msg}",
                conn.id,
                redact_url(&url)
            );
            conn.post(move |store, c| {
                if !c.active(&store.data().rt.rna) {
                    return Ok(());
                }
                c.report_handshake(false, true, Some(("WebTransportError", "session")), -1.0);
                c.closed.store(true, Ordering::SeqCst);
                c.emit("rbx_wasm_rna_on_connect_error", vec![Arg::Int(c.id.into())]);
                Ok(())
            });
            return;
        }
    };
    let wt = Arc::new(wt);
    let max_dgram = wt.max_datagram_size().unwrap_or(0);
    tracing::info!(
        "[WASM-RNA] connected id={} to {} (max datagram {max_dgram})",
        conn.id,
        redact_url(&url)
    );
    conn.post(move |store, c| {
        if !c.active(&store.data().rt.rna) {
            return Ok(());
        }
        c.report_handshake(true, false, None, -1.0);
        c.emit(
            "rbx_wasm_rna_on_connect_success",
            vec![Arg::Int(c.id.into()), Arg::Int(max_dgram as i64)],
        );
        Ok(())
    });
    tokio::spawn(accept_streams(conn.clone(), wt.clone()));
    tokio::spawn(receive_datagrams(conn.clone(), wt.clone()));
    if conn.stats_ms != 0 {
        tokio::spawn(report_stats(conn.clone(), wt.clone()));
    }
    for c in backlog {
        handle_cmd(&conn, &wt, c);
    }
    let closed = wt.closed();
    tokio::pin!(closed);
    loop {
        tokio::select! {
            err = &mut closed => {
                on_closed(&conn, err);
                return;
            }
            c = cmds.recv() => match c {
                None | Some(Cmd::Close) => {
                    wt.close(VarInt::from_u32(0), b"");
                    return;
                }
                Some(c) => handle_cmd(&conn, &wt, c),
            },
        }
    }
}

fn on_closed(conn: &Arc<Conn>, err: ConnectionError) {
    tracing::info!("[WASM-RNA] connection id={} closed: {err}", conn.id);
    conn.post(move |store, c| {
        let rna = &store.data().rt.rna;
        if c.fix_ownership && !rna.is_current(c) {
            return Ok(());
        }
        if !c.closed.swap(true, Ordering::SeqCst) {
            if let ConnectionError::ApplicationClosed(ac) = &err {
                let code = u32::try_from(ac.code().into_inner()).unwrap_or(0);
                c.report_handshake(false, true, None, f64::from(code));
                let class = reason_class(ac.reason());
                c.emit(
                    "rbx_wasm_rna_on_connection_closed",
                    vec![
                        Arg::Int(c.id.into()),
                        Arg::Int(code.into()),
                        Arg::Int(class.unwrap_or(0).into()),
                        Arg::Bool(class.is_some()),
                    ],
                );
            } else {
                c.report_handshake(false, true, Some(("WebTransportError", "session")), -1.0);
                c.emit("rbx_wasm_rna_on_connect_error", vec![Arg::Int(c.id.into())]);
            }
        }
        rna.remove(c);
        Ok(())
    });
}

fn handle_cmd(conn: &Arc<Conn>, wt: &Arc<Connection>, cmd: Cmd) {
    match cmd {
        Cmd::OpenStream(sid, rx) => {
            tokio::spawn(send_stream(conn.clone(), wt.clone(), sid, rx));
        }
        Cmd::Datagram(data, hi, lo) => {
            let name = match wt.send_datagram(&data) {
                Ok(()) => "rbx_wasm_rna_on_datagram_acked",
                Err(_) => "rbx_wasm_rna_on_datagram_lost",
            };
            datagram_result(conn, name, hi, lo);
        }
        Cmd::Close => {}
    }
}

fn datagram_result(conn: &Arc<Conn>, name: &'static str, hi: i32, lo: i32) {
    conn.post(move |store, c| {
        if c.fix_ownership && !c.active(&store.data().rt.rna) {
            return Ok(());
        }
        c.emit(
            name,
            vec![
                Arg::Int(c.id.into()),
                Arg::Int(hi.into()),
                Arg::Int(lo.into()),
            ],
        );
        Ok(())
    });
}

async fn send_stream(
    conn: Arc<Conn>,
    wt: Arc<Connection>,
    sid: u32,
    mut rx: mpsc::UnboundedReceiver<SendCmd>,
) {
    let opened = match wt.open_uni().await {
        Ok(o) => o.await.map_err(|e| e.to_string()),
        Err(e) => Err(e.to_string()),
    };
    let mut stream = match opened {
        Ok(s) => Some(s),
        Err(e) => {
            conn.post(move |store, c| {
                c.on_write_failed(&store.data().rt, sid, &e);
                Ok(())
            });
            None
        }
    };
    while let Some(cmd) = rx.recv().await {
        match cmd {
            SendCmd::Write(data) => {
                let Some(s) = stream.as_mut() else {
                    if !conn.fix_ownership {
                        conn.post(move |store, c| {
                            c.on_write_failed(&store.data().rt, sid, "stream closed");
                            Ok(())
                        });
                    }
                    continue;
                };
                let len = data.len();
                match s.write_all(&data).await {
                    Ok(()) => conn.post(move |store, c| {
                        if c.fix_ownership {
                            let write_closed = Runtime::lock(&c.streams)
                                .send
                                .get(&sid)
                                .is_none_or(|s| s.write_closed);
                            if !c.active(&store.data().rt.rna) || write_closed {
                                return Ok(());
                            }
                        }
                        c.emit(
                            "rbx_wasm_rna_on_stream_write_success",
                            vec![
                                Arg::Int(c.id.into()),
                                Arg::Int(sid.into()),
                                Arg::Int(len as i64),
                            ],
                        );
                        Ok(())
                    }),
                    Err(e) => {
                        stream = None;
                        let e = e.to_string();
                        conn.post(move |store, c| {
                            c.on_write_failed(&store.data().rt, sid, &e);
                            Ok(())
                        });
                    }
                }
            }
            SendCmd::Finish => {
                if let Some(mut s) = stream.take()
                    && let Err(e) = s.finish().await
                {
                    tracing::warn!(
                        "[WASM-RNA] stream writer close failed id={} streamId={sid}: {e}",
                        conn.id
                    );
                }
            }
        }
    }
}

async fn accept_streams(conn: Arc<Conn>, wt: Arc<Connection>) {
    let mut next = 3u32;
    while let Ok(stream) = wt.accept_uni().await {
        let sid = next;
        next += 4;
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(recv_stream(conn.clone(), stream, sid, rx));
        conn.post(move |store, c| {
            if !c.active(&store.data().rt.rna) {
                return Ok(());
            }
            Runtime::lock(&c.streams).recv.insert(
                sid,
                RecvState {
                    reader: tx,
                    paused: true,
                    cancelled: false,
                    read_in_flight: false,
                    pending: None,
                    awaiting_consumption: false,
                },
            );
            c.emit(
                "rbx_wasm_rna_on_stream_accepted",
                vec![Arg::Int(c.id.into()), Arg::Int(sid.into())],
            );
            Ok(())
        });
    }
}

async fn recv_stream(
    conn: Arc<Conn>,
    mut stream: RecvStream,
    sid: u32,
    mut rx: mpsc::UnboundedReceiver<ReadCmd>,
) {
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        match rx.recv().await {
            Some(ReadCmd::Read) => {}
            Some(ReadCmd::Stop) | None => {
                stream.stop(VarInt::from_u32(0));
                return;
            }
        }
        let res = tokio::select! {
            r = stream.read(&mut buf) => r,
            c = rx.recv() => {
                // Only a stop/drop can arrive while a read is in flight.
                if matches!(c, Some(ReadCmd::Stop) | None) {
                    stream.stop(VarInt::from_u32(0));
                    return;
                }
                continue;
            }
        };
        let res = res.map(|n| n.map(|n| buf[..n].to_vec()));
        let done = !matches!(res, Ok(Some(_)));
        conn.post(move |store, c| c.on_read(&store.data().rt, sid, res));
        if done {
            return;
        }
    }
}

async fn receive_datagrams(conn: Arc<Conn>, wt: Arc<Connection>) {
    while let Ok(d) = wt.receive_datagram().await {
        let data = d.payload();
        conn.post(move |store, c| {
            let rt = store.data().rt.clone();
            if !c.active(&rt.rna) {
                return Ok(());
            }
            if data.len() > c.ring.slot_size as usize
                || c.try_write_ring(&rt, KIND_DATAGRAM, 0, &data)? == 0
            {
                c.dropped_datagrams.fetch_add(1, Ordering::Relaxed);
            }
            Ok(())
        });
    }
}

/// The glue's `getStats` poll, from quinn's connection statistics. -1 = not available.
async fn report_stats(conn: Arc<Conn>, wt: Arc<Connection>) {
    let mut tick = tokio::time::interval(Duration::from_millis(u64::from(conn.stats_ms)));
    loop {
        tick.tick().await;
        let q = wt.quic_connection();
        if q.close_reason().is_some() || conn.closed.load(Ordering::SeqCst) {
            return;
        }
        let s = q.stats();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let values = [
            ms(s.path.rtt),
            -1.0,
            -1.0,
            -1.0,
            s.path.sent_packets as f64,
            s.udp_tx.bytes as f64,
            -1.0,
            s.udp_rx.datagrams as f64,
            s.udp_rx.bytes as f64,
            s.path.lost_packets as f64,
            s.path.lost_bytes as f64,
            0.0, // replaced with our dropped-datagram count on the owner thread
            -1.0,
            -1.0,
            -1.0,
            -1.0,
        ];
        conn.post(move |store, c| {
            if !c.active(&store.data().rt.rna) {
                return Ok(());
            }
            let mut args = vec![Arg::Int(c.id.into())];
            args.extend(values.iter().map(|v| Arg::F64(*v)));
            args[12] = Arg::F64(f64::from(c.dropped_datagrams.load(Ordering::Relaxed)));
            c.emit("rbx_wasm_rna_on_connection_stats", args);
            Ok(())
        });
    }
}

/// `js_web_client_start_webtransport_probe`: try a plain connection and record the outcome.
async fn probe(url: String, timeout: Duration) -> &'static str {
    if !url.starts_with("https://") {
        return "invalid_url";
    }
    match tokio::time::timeout(timeout, open(&url, Vec::new())).await {
        Ok(Ok((_e, c))) => {
            c.close(VarInt::from_u32(0), b"");
            "succeeded"
        }
        Ok(Err(e)) => {
            tracing::info!("[WebTransport probe] {}: {e:#}", redact_url(&url));
            "failed"
        }
        Err(_) => "timed_out",
    }
}

fn decode_hash(b64: &str) -> Option<Sha256Digest> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
    Some(Sha256Digest::new(bytes.try_into().ok()?))
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "rbx_wasm_rna_is_supported_js", |_c| -> i32 { Ok(1) });
    imp!(
        r,
        "rbx_wasm_rna_connect_js",
        |c,
         id: i32,
         url: u32,
         hashes: u32,
         nhashes: i32,
         data: u32,
         head: u32,
         tail: u32,
         slot_size: i32,
         slot_count: i32,
         stream_error_codes: i32,
         fix_ownership: i32,
         _datagram_compat: i32,
         report_handshake: i32,
         stats_ms: i32| {
            let rt = c.data().rt.clone();
            let id = id as u32;
            let url = rt.mem.cstr(url)?;
            let mut digests = Vec::new();
            for i in 0..nhashes.max(0) as u32 {
                let s = rt.mem.cstr(rt.mem.u32(hashes + 4 * i)?)?;
                if let Some(d) = decode_hash(&s) {
                    digests.push(d);
                } else {
                    tracing::warn!("[WASM-RNA] bad certificate hash #{i}");
                }
            }
            tracing::info!(
                "[{}] [WASM-RNA] connect id={id} {} ({} cert hashes, ring {}x{}, flags l={stream_error_codes} f={fix_ownership} h={report_handshake} stats={stats_ms}ms)",
                c.data().name,
                redact_url(&url),
                digests.len(),
                slot_count,
                slot_size
            );
            let (tx, rx) = mpsc::unbounded_channel();
            let conn = Arc::new(Conn {
                id,
                queue: c.data().queue.clone(),
                ring: Ring {
                    data,
                    head,
                    tail,
                    slot_size: slot_size.max(0) as u32,
                    slot_count: slot_count.max(0) as u32,
                },
                stream_error_codes: stream_error_codes != 0,
                fix_ownership: fix_ownership != 0,
                report_handshake: AtomicBool::new(report_handshake != 0),
                stats_ms: stats_ms.max(0) as u32,
                closed: AtomicBool::new(false),
                dropped_datagrams: AtomicU32::new(0),
                streams: Mutex::default(),
                cmd: tx,
            });
            Runtime::lock(&rt.rna.conns).insert(id, conn.clone());
            rt.net.handle().spawn(session(conn, url, digests, rx));
            Ok(())
        }
    );
    imp!(r, "rbx_wasm_rna_close_js", |c, id: i32| {
        let rt = c.data().rt.clone();
        let id = id as u32;
        if let Some(conn) = rt.rna.find(id) {
            conn.report_handshake(false, false, None, -1.0);
            conn.closed.store(true, Ordering::SeqCst);
            let _ = conn.cmd.send(Cmd::Close);
            rt.rna.remove(&conn);
        }
        c.data().queue.post(Box::new(move |store| {
            callback(
                store,
                "rbx_wasm_rna_on_close_complete",
                &[Arg::Int(id.into())],
            )
        }));
        Ok(())
    });
    imp!(r, "rbx_wasm_rna_send_connection_close_js", |c, id: i32| {
        if let Some(conn) = c.data().rt.rna.find(id as u32) {
            conn.report_handshake(false, false, None, -1.0);
            conn.closed.store(true, Ordering::SeqCst);
            let _ = conn.cmd.send(Cmd::Close);
        }
        Ok(())
    });
    imp!(r, "rbx_wasm_rna_open_stream_js", |c, id: i32, sid: u32| {
        let rt = c.data().rt.clone();
        let Some(conn) = rt.rna.find(id as u32) else {
            return Ok(());
        };
        if !conn.active(&rt.rna) {
            return Ok(());
        }
        let (tx, rx) = mpsc::unbounded_channel();
        Runtime::lock(&conn.streams).send.insert(
            sid,
            SendState {
                tx,
                write_closed: false,
            },
        );
        let _ = conn.cmd.send(Cmd::OpenStream(sid, rx));
        Ok(())
    });
    imp!(
        r,
        "rbx_wasm_rna_write_stream_js",
        |c, id: i32, sid: u32, ptr: u32, len: u32| {
            let rt = c.data().rt.clone();
            let id = id as u32;
            let conn = rt.rna.find(id);
            let sent = conn.as_ref().is_some_and(|conn| {
                if !conn.active(&rt.rna) {
                    return false;
                }
                let streams = Runtime::lock(&conn.streams);
                let Some(s) = streams.send.get(&sid) else {
                    return false;
                };
                if conn.fix_ownership && s.write_closed {
                    return false;
                }
                rt.mem
                    .read_bytes(ptr, len as usize)
                    .is_ok_and(|data| s.tx.send(SendCmd::Write(data)).is_ok())
            });
            if !sent {
                c.data().queue.post(Box::new(move |store| {
                    callback(
                        store,
                        "rbx_wasm_rna_on_stream_write_error",
                        &[Arg::Int(id.into()), Arg::Int(sid.into())],
                    )
                }));
            }
            Ok(())
        }
    );
    imp!(
        r,
        "rbx_wasm_rna_shutdown_stream_write_js",
        |c, id: i32, sid: u32| {
            if let Some(conn) = c.data().rt.rna.find(id as u32)
                && let Some(s) = Runtime::lock(&conn.streams).send.get_mut(&sid)
            {
                s.write_closed = true;
                let _ = s.tx.send(SendCmd::Finish);
            }
            Ok(())
        }
    );
    imp!(
        r,
        "rbx_wasm_rna_send_datagram_js",
        |c, id: i32, ptr: u32, len: u32, hi: i32, lo: i32| {
            let rt = c.data().rt.clone();
            let id = id as u32;
            let queued = rt.rna.find(id).is_some_and(|conn| {
                !conn.closed.load(Ordering::SeqCst)
                    && rt
                        .mem
                        .read_bytes(ptr, len as usize)
                        .is_ok_and(|data| conn.cmd.send(Cmd::Datagram(data, hi, lo)).is_ok())
            });
            if !queued {
                c.data().queue.post(Box::new(move |store| {
                    callback(
                        store,
                        "rbx_wasm_rna_on_datagram_lost",
                        &[
                            Arg::Int(id.into()),
                            Arg::Int(hi.into()),
                            Arg::Int(lo.into()),
                        ],
                    )
                }));
            }
            Ok(())
        }
    );
    imp!(
        r,
        "rbx_wasm_rna_pause_stream_read_js",
        |c, id: i32, sid: u32| {
            if let Some(conn) = c.data().rt.rna.find(id as u32)
                && let Some(s) = Runtime::lock(&conn.streams).recv.get_mut(&sid)
            {
                s.paused = true;
            }
            Ok(())
        }
    );
    imp!(
        r,
        "rbx_wasm_rna_resume_stream_read_js",
        |c, id: i32, sid: u32| {
            let rt = c.data().rt.clone();
            let Some(conn) = rt.rna.find(id as u32) else {
                return Ok(());
            };
            if !conn.active(&rt.rna) {
                return Ok(());
            }
            let resumed = match Runtime::lock(&conn.streams).recv.get_mut(&sid) {
                Some(s) if !s.cancelled => {
                    s.paused = false;
                    true
                }
                _ => false,
            };
            if resumed {
                conn.pump(&rt, sid)?;
            }
            Ok(())
        }
    );
    imp!(
        r,
        "rbx_wasm_rna_shutdown_stream_read_js",
        |c, id: i32, sid: u32| {
            if let Some(conn) = c.data().rt.rna.find(id as u32)
                && let Some(s) = Runtime::lock(&conn.streams).recv.get_mut(&sid)
            {
                s.cancelled = true;
                s.paused = true;
                s.pending = None;
                let _ = s.reader.send(ReadCmd::Stop);
            }
            Ok(())
        }
    );
    imp!(
        r,
        "rbx_wasm_rna_receive_ring_consumed_js",
        |c, id: i32, kind: u32, sid: u32| {
            let rt = c.data().rt.clone();
            if let Some(conn) = rt.rna.find(id as u32)
                && !conn.closed.load(Ordering::SeqCst)
            {
                conn.on_consumed(&rt, kind, sid)?;
            }
            Ok(())
        }
    );
    imp!(
        r,
        "js_web_client_start_webtransport_probe",
        |c, url: u32, timeout_ms: i32| {
            let rt = c.data().rt.clone();
            let url = rt.mem.cstr(url)?;
            let slot = rt.rna.probe.clone();
            let timeout = Duration::from_millis(timeout_ms.max(0) as u64);
            rt.net.handle().spawn(async move {
                let r = probe(url, timeout).await;
                tracing::info!("[WebTransport probe] {r}");
                *Runtime::lock(&slot) = Some(r);
            });
            Ok(())
        }
    );
    imp!(
        r,
        "js_web_client_take_webtransport_probe_result",
        |c, buf: u32, cap: i32| -> i32 {
            let rt = c.data().rt.clone();
            let Some(r) = Runtime::lock(&rt.rna.probe).take() else {
                return Ok(0);
            };
            rt.mem.write_cstr(buf, r, cap.max(0) as usize)?;
            Ok(1)
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn close_reason_classes() {
        assert_eq!(reason_class(b""), None);
        assert_eq!(reason_class(b"short"), None);
        assert_eq!(reason_class(b"RBX1:0000012a"), Some(0x12a));
        assert_eq!(reason_class(b"RBX1:XYZ"), Some(0));
        assert_eq!(reason_class(b"ABCDefgh"), Some(0x4142_4344));
        assert_eq!(
            reason_class("\u{e9}\u{e9}\u{e9}\u{e9}xxxx".as_bytes()),
            Some(0)
        );
    }

    #[test]
    fn stream_error_codes() {
        assert_eq!(wt_error_code(WT_ERROR_FIRST), Some(0));
        assert_eq!(wt_error_code(WT_ERROR_FIRST + 0x1d), Some(0x1d));
        assert_eq!(wt_error_code(WT_ERROR_FIRST + 0x1e), None);
        assert_eq!(wt_error_code(WT_ERROR_FIRST + 0x1f), Some(0x1e));
        assert_eq!(wt_error_code(5), None);
    }

    #[test]
    fn cert_hash() {
        let h = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
        assert_eq!(decode_hash(&h).map(|d| *d.as_ref()), Some([7u8; 32]));
        assert!(decode_hash("AAAA").is_none());
    }
}
