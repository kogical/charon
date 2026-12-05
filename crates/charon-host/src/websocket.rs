//! Emscripten WebSocket API (`emscripten_websocket_*`) backed by `tokio-tungstenite` over
//! rustls.
//!
//! Network I/O runs on tokio tasks; every callback (`onopen`, `onmessage`, `onerror`, `onclose`)
//! is posted to `rt.main_queue` so wasm never runs on tokio workers. The `.ROBLOSECURITY` cookie
//! is attached only to `*.roblox.com` hosts (via `Net::cookie_header_for`) and is never logged.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use wasmtime::Store;

use crate::imp;
use crate::imports::Reg;
use crate::net::{PAGE_ORIGIN, USER_AGENT};
use crate::runtime::{
    Ctx, Runtime, call_indirect_typed, handle_call, host_alloc_bytes, host_alloc_cstr, host_free,
    host_malloc,
};

const EMSCRIPTEN_RESULT_INVALID_TARGET: i32 = -3;
const EMSCRIPTEN_RESULT_INVALID_PARAM: i32 = -5;
const SOCKET_EVENT_SIZE: u32 = 520;

#[derive(Debug, Clone, Copy)]
struct Callback {
    cb: u32,
    user_data: u32,
}

#[derive(Debug, Default)]
struct Callbacks {
    onopen: Option<Callback>,
    onmessage: Option<Callback>,
    onerror: Option<Callback>,
    onclose: Option<Callback>,
}

enum OutMsg {
    Text(String),
    Binary(Vec<u8>),
    Close(Option<CloseFrame>),
}

struct Socket {
    tx: mpsc::UnboundedSender<OutMsg>,
    cbs: Callbacks,
}

#[derive(Default)]
struct State {
    next_id: i32,
    sockets: HashMap<i32, Socket>,
    event_buf: u32,
}

/// WebSocket table owned by [`Runtime`].
#[derive(Default)]
pub struct WebSockets {
    state: Mutex<State>,
}

impl std::fmt::Debug for WebSockets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebSockets").finish_non_exhaustive()
    }
}

fn redacted_url(url: &str) -> &str {
    url.split('?').next().unwrap_or(url)
}

fn event_buf(store: &mut Store<Ctx>, rt: &Runtime, id: i32) -> wasmtime::Result<u32> {
    let existing = Runtime::lock(&rt.websockets.state).event_buf;
    let p = if existing != 0 {
        existing
    } else {
        let p = host_malloc(store, SOCKET_EVENT_SIZE)?;
        rt.mem.fill(p, 0, SOCKET_EVENT_SIZE as usize)?;
        Runtime::lock(&rt.websockets.state).event_buf = p;
        p
    };
    rt.mem.set_u32(p, id as u32)?;
    Ok(p)
}

fn invoke_cb(
    store: &mut Store<Ctx>,
    rt: &Runtime,
    label: &str,
    cb: Callback,
    ev: u32,
) -> wasmtime::Result<()> {
    let r = call_indirect_typed::<(u32, u32, u32), i32>(store, cb.cb, (0, ev, cb.user_data))
        .map(|_| ());
    if let Err(e) = handle_call(store, label, r) {
        if rt.exiting.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(e);
        }
        tracing::error!("[WS] {label} failed: {e:?}");
    }
    Ok(())
}

fn post_open(rt: &Arc<Runtime>, id: i32) {
    let rt2 = Arc::clone(rt);
    rt.main_queue.post(Box::new(move |store| {
        let cb = Runtime::lock(&rt2.websockets.state)
            .sockets
            .get(&id)
            .and_then(|s| s.cbs.onopen);
        if let Some(cb) = cb {
            let ev = event_buf(store, &rt2, id)?;
            invoke_cb(store, &rt2, "ws onopen", cb, ev)?;
        }
        Ok(())
    }));
}

fn post_error(rt: &Arc<Runtime>, id: i32) {
    let rt2 = Arc::clone(rt);
    rt.main_queue.post(Box::new(move |store| {
        let cb = Runtime::lock(&rt2.websockets.state)
            .sockets
            .get(&id)
            .and_then(|s| s.cbs.onerror);
        if let Some(cb) = cb {
            let ev = event_buf(store, &rt2, id)?;
            invoke_cb(store, &rt2, "ws onerror", cb, ev)?;
        }
        Ok(())
    }));
}

fn post_close(rt: &Arc<Runtime>, id: i32, was_clean: bool, code: u16, reason: String) {
    let rt2 = Arc::clone(rt);
    rt.main_queue.post(Box::new(move |store| {
        let cb = Runtime::lock(&rt2.websockets.state)
            .sockets
            .get(&id)
            .and_then(|s| s.cbs.onclose);
        if let Some(cb) = cb {
            let ev = event_buf(store, &rt2, id)?;
            rt2.mem.set_u8(ev + 4, u8::from(was_clean))?;
            rt2.mem.set_u16(ev + 6, code)?;
            rt2.mem.write_cstr(ev + 8, &reason, 512)?;
            invoke_cb(store, &rt2, "ws onclose", cb, ev)?;
        }
        Ok(())
    }));
}

enum InPayload {
    Text(String),
    Binary(Vec<u8>),
}

fn post_message(rt: &Arc<Runtime>, id: i32, payload: InPayload) {
    let rt2 = Arc::clone(rt);
    rt.main_queue.post(Box::new(move |store| {
        let cb = Runtime::lock(&rt2.websockets.state)
            .sockets
            .get(&id)
            .and_then(|s| s.cbs.onmessage);
        let Some(cb) = cb else {
            return Ok(());
        };
        let (data_ptr, num_bytes, is_text) = match payload {
            InPayload::Text(s) => {
                let len = s.len() + 1;
                let p = host_alloc_cstr(store, &s)?;
                (p, len as u32, 1u8)
            }
            InPayload::Binary(b) => {
                let len = b.len();
                let p = host_alloc_bytes(store, &b)?;
                (p, len as u32, 0u8)
            }
        };
        let ev = event_buf(store, &rt2, id)?;
        rt2.mem.set_u32(ev + 4, data_ptr)?;
        rt2.mem.set_u32(ev + 8, num_bytes)?;
        rt2.mem.set_u8(ev + 12, is_text)?;
        let res = invoke_cb(store, &rt2, "ws onmessage", cb, ev);
        let _ = host_free(store, data_ptr);
        res
    }));
}

async fn run_socket(
    rt: Arc<Runtime>,
    id: i32,
    url: String,
    protocols: Option<String>,
    mut rx: mpsc::UnboundedReceiver<OutMsg>,
) {
    let safe_url = redacted_url(&url).to_owned();
    let mut req = match url.as_str().into_client_request() {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("[WS #{id}] bad url {safe_url}: {e}");
            post_error(&rt, id);
            post_close(&rt, id, false, 1006, String::new());
            return;
        }
    };
    let headers = req.headers_mut();
    if let Ok(v) = HeaderValue::from_str(USER_AGENT) {
        headers.insert("user-agent", v);
    }
    if let Ok(v) = HeaderValue::from_str(PAGE_ORIGIN) {
        headers.insert("origin", v);
    }
    if let Some(cookie) = rt.net.cookie_header_for(&url)
        && let Ok(v) = HeaderValue::from_str(&cookie)
    {
        headers.insert("cookie", v);
    }
    if let Some(protos) = protocols
        && !protos.is_empty()
        && let Ok(v) = HeaderValue::from_str(&protos)
    {
        headers.insert("sec-websocket-protocol", v);
    }

    tracing::info!("[WS #{id}] connecting {safe_url}");
    let ws = match tokio_tungstenite::connect_async(req).await {
        Ok((ws, resp)) => {
            tracing::info!("[WS #{id}] connected {safe_url} (HTTP {})", resp.status());
            ws
        }
        Err(e) => {
            tracing::warn!("[WS #{id}] connect {safe_url} failed: {e}");
            post_error(&rt, id);
            post_close(&rt, id, false, 1006, String::new());
            return;
        }
    };

    post_open(&rt, id);
    let (mut sink, mut stream) = ws.split();

    let (mut was_clean, mut code, mut reason) = (false, 1006u16, String::new());
    loop {
        tokio::select! {
            out = rx.recv() => {
                match out {
                    Some(OutMsg::Text(t)) => {
                        if let Err(e) = sink.send(Message::Text(t.into())).await {
                            tracing::debug!("[WS #{id}] send text failed: {e}");
                            post_error(&rt, id);
                            break;
                        }
                    }
                    Some(OutMsg::Binary(b)) => {
                        if let Err(e) = sink.send(Message::Binary(b.into())).await {
                            tracing::debug!("[WS #{id}] send binary failed: {e}");
                            post_error(&rt, id);
                            break;
                        }
                    }
                    Some(OutMsg::Close(frame)) => {
                        let _ = sink.send(Message::Close(frame)).await;
                        was_clean = true;
                        code = 1000;
                        break;
                    }
                    None => {
                        let _ = sink.send(Message::Close(None)).await;
                        return;
                    }
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(Message::Text(t))) => {
                        post_message(&rt, id, InPayload::Text(t.to_string()));
                    }
                    Some(Ok(Message::Binary(b))) => {
                        post_message(&rt, id, InPayload::Binary(b.to_vec()));
                    }
                    Some(Ok(Message::Ping(p))) => {
                        let _ = sink.send(Message::Pong(p)).await;
                    }
                    Some(Ok(Message::Pong(_) | Message::Frame(_))) => {}
                    Some(Ok(Message::Close(frame))) => {
                        was_clean = true;
                        if let Some(f) = frame {
                            code = u16::from(f.code);
                            reason = f.reason.to_string();
                        } else {
                            code = 1000;
                        }
                        tracing::info!("[WS #{id}] closed by peer (code={code} reason={reason:?})");
                        break;
                    }
                    Some(Err(e)) => {
                        tracing::debug!("[WS #{id}] read error: {e}");
                        post_error(&rt, id);
                        break;
                    }
                    None => {
                        tracing::debug!("[WS #{id}] stream ended");
                        break;
                    }
                }
            }
        }
    }
    post_close(&rt, id, was_clean, code, reason);
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "emscripten_websocket_new", |c, attrs: u32| -> i32 {
        if attrs == 0 {
            return Ok(EMSCRIPTEN_RESULT_INVALID_PARAM);
        }
        let rt = c.data().rt.clone();
        let url_ptr = rt.mem.u32(attrs)?;
        if url_ptr == 0 {
            return Ok(EMSCRIPTEN_RESULT_INVALID_PARAM);
        }
        let url = rt.mem.cstr(url_ptr)?;
        let proto_ptr = rt.mem.u32(attrs + 4)?;
        let protocols = if proto_ptr != 0 {
            Some(rt.mem.cstr(proto_ptr)?)
        } else {
            None
        };
        let (tx, rx) = mpsc::unbounded_channel();
        let id = {
            let mut s = Runtime::lock(&rt.websockets.state);
            s.next_id += 1;
            let id = s.next_id;
            s.sockets.insert(
                id,
                Socket {
                    tx,
                    cbs: Callbacks::default(),
                },
            );
            id
        };
        let rt_task = Arc::clone(&rt);
        rt.net
            .handle()
            .spawn(run_socket(rt_task, id, url, protocols, rx));
        Ok(id)
    });

    imp!(
        r,
        "emscripten_websocket_set_onopen_callback_on_thread",
        |c, sock: i32, user: u32, cb: u32, _th: u32| -> i32 {
            let mut s = Runtime::lock(&c.data().rt.websockets.state);
            let Some(ws) = s.sockets.get_mut(&sock) else {
                return Ok(EMSCRIPTEN_RESULT_INVALID_TARGET);
            };
            ws.cbs.onopen = (cb != 0).then_some(Callback {
                cb,
                user_data: user,
            });
            Ok(0)
        }
    );
    imp!(
        r,
        "emscripten_websocket_set_onmessage_callback_on_thread",
        |c, sock: i32, user: u32, cb: u32, _th: u32| -> i32 {
            let mut s = Runtime::lock(&c.data().rt.websockets.state);
            let Some(ws) = s.sockets.get_mut(&sock) else {
                return Ok(EMSCRIPTEN_RESULT_INVALID_TARGET);
            };
            ws.cbs.onmessage = (cb != 0).then_some(Callback {
                cb,
                user_data: user,
            });
            Ok(0)
        }
    );
    imp!(
        r,
        "emscripten_websocket_set_onerror_callback_on_thread",
        |c, sock: i32, user: u32, cb: u32, _th: u32| -> i32 {
            let mut s = Runtime::lock(&c.data().rt.websockets.state);
            let Some(ws) = s.sockets.get_mut(&sock) else {
                return Ok(EMSCRIPTEN_RESULT_INVALID_TARGET);
            };
            ws.cbs.onerror = (cb != 0).then_some(Callback {
                cb,
                user_data: user,
            });
            Ok(0)
        }
    );
    imp!(
        r,
        "emscripten_websocket_set_onclose_callback_on_thread",
        |c, sock: i32, user: u32, cb: u32, _th: u32| -> i32 {
            let mut s = Runtime::lock(&c.data().rt.websockets.state);
            let Some(ws) = s.sockets.get_mut(&sock) else {
                return Ok(EMSCRIPTEN_RESULT_INVALID_TARGET);
            };
            ws.cbs.onclose = (cb != 0).then_some(Callback {
                cb,
                user_data: user,
            });
            Ok(0)
        }
    );

    imp!(r, "emscripten_websocket_send_utf8_text", |c,
                                                    sock: i32,
                                                    text: u32|
     -> i32 {
        let rt = c.data().rt.clone();
        let text = rt.mem.cstr(text)?;
        let s = Runtime::lock(&rt.websockets.state);
        let Some(ws) = s.sockets.get(&sock) else {
            return Ok(EMSCRIPTEN_RESULT_INVALID_TARGET);
        };
        let _ = ws.tx.send(OutMsg::Text(text));
        Ok(0)
    });
    imp!(r, "emscripten_websocket_send_binary", |c,
                                                 sock: i32,
                                                 data: u32,
                                                 len: u32|
     -> i32 {
        let rt = c.data().rt.clone();
        let bytes = rt.mem.read_bytes(data, len as usize)?;
        let s = Runtime::lock(&rt.websockets.state);
        let Some(ws) = s.sockets.get(&sock) else {
            return Ok(EMSCRIPTEN_RESULT_INVALID_TARGET);
        };
        let _ = ws.tx.send(OutMsg::Binary(bytes));
        Ok(0)
    });
    imp!(r, "emscripten_websocket_close", |c,
                                           sock: i32,
                                           code: i32,
                                           reason: u32|
     -> i32 {
        let rt = c.data().rt.clone();
        let reason = if reason != 0 {
            rt.mem.cstr(reason)?
        } else {
            String::new()
        };
        let frame = (code != 0 || !reason.is_empty()).then(|| CloseFrame {
            code: if code != 0 {
                CloseCode::from(code as u16)
            } else {
                CloseCode::Normal
            },
            reason: reason.into(),
        });
        let s = Runtime::lock(&rt.websockets.state);
        let Some(ws) = s.sockets.get(&sock) else {
            return Ok(EMSCRIPTEN_RESULT_INVALID_TARGET);
        };
        let _ = ws.tx.send(OutMsg::Close(frame));
        Ok(0)
    });
    imp!(r, "emscripten_websocket_delete", |c, sock: i32| -> i32 {
        let mut s = Runtime::lock(&c.data().rt.websockets.state);
        if s.sockets.remove(&sock).is_some() {
            Ok(0)
        } else {
            Ok(EMSCRIPTEN_RESULT_INVALID_TARGET)
        }
    });
    Ok(())
}
