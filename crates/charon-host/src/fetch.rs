//! Engine HTTP: `emscripten_start_fetch` (the glue's XHR path) and `js_fetch_file` (VFS assets).
//!
//! `emscripten_fetch_t` layout, from the glue:
//!
//! | off | field |
//! |---|---|
//! | 0 | id (u32) |
//! | 8 | url (char*) |
//! | 12 | data (char*) |
//! | 16 | numBytes (u64) |
//! | 24 | dataOffset (u64) |
//! | 32 | totalBytes (u64) |
//! | 40 | readyState (u16) |
//! | 42 | status (u16) |
//! | 44 | statusText (char[64]) |
//! | 108 | attributes (`emscripten_fetch_attr_t`, below) |
//! | 200 | responseUrl (char*, malloc'd) |
//!
//! Attributes (relative to 108): `requestMethod` char[32] at 0, callbacks onsuccess/onerror/
//! onprogress/onreadystatechange at 36/40/44/48, flags at 52, timeout ms at 56, withCredentials
//! (u8) at 60, userName 68, password 72, requestHeaders (char** pairs) 76, overriddenMimeType 80,
//! requestData 84, requestDataSize 88.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use wasmtime::{AsContextMut, Store};

use crate::imp;
use crate::imports::Reg;
use crate::net::{Request, Response, redact_url};
use crate::runtime::{
    Ctx, Runtime, call_indirect_typed, handle_call, host_alloc_cstr, host_realloc,
};

const LOAD_TO_MEMORY: u32 = 1;
const STREAM_DATA: u32 = 2;
const SYNCHRONOUS: u32 = 64;
const ATTR: u32 = 108;

#[derive(Debug, Default)]
struct FetchRec {
    headers: String,
}

/// Live fetches (the glue's `Fetch.xhrs`).
#[derive(Debug, Default)]
pub struct Fetches {
    next: AtomicU32,
    live: Mutex<HashMap<u32, FetchRec>>,
}

impl Fetches {
    fn alloc(&self) -> u32 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        Runtime::lock(&self.live).insert(id, FetchRec::default());
        id
    }
    fn alive(&self, id: u32) -> bool {
        Runtime::lock(&self.live).contains_key(&id)
    }
}

struct Attrs {
    onsuccess: u32,
    onerror: u32,
    onprogress: u32,
    onreadystate: u32,
    flags: u32,
}

#[allow(clippy::many_single_char_names)]
fn read_request(rt: &Runtime, f: u32) -> wasmtime::Result<(Request, Attrs)> {
    let mem = rt.mem;
    let a = f + ATTR;
    let url = mem.cstr(mem.u32(f + 8)?)?;
    let mut method = mem.str_n(a, 32)?;
    if method.is_empty() {
        method = "GET".into();
    }
    let flags = mem.u32(a + 52)?;
    let timeout = mem.u32(a + 56)?;
    let with_credentials = mem.u8(a + 60)? != 0;
    let mut headers = Vec::new();
    let mut h = mem.u32(a + 76)?;
    if h != 0 {
        loop {
            let (k, v) = (mem.u32(h)?, mem.u32(h + 4)?);
            if k == 0 || v == 0 {
                break;
            }
            headers.push((mem.cstr(k)?, mem.cstr(v)?));
            h += 8;
        }
    }
    let (data, size) = (mem.u32(a + 84)?, mem.u32(a + 88)?);
    let body = (data != 0 && size != 0)
        .then(|| mem.read_bytes(data, size as usize))
        .transpose()?;
    let req = Request {
        method,
        url,
        headers,
        body,
        timeout: (timeout != 0 && flags & SYNCHRONOUS == 0)
            .then(|| Duration::from_millis(u64::from(timeout))),
        credentials: with_credentials,
    };
    let attrs = Attrs {
        onsuccess: mem.u32(a + 36)?,
        onerror: mem.u32(a + 40)?,
        onprogress: mem.u32(a + 44)?,
        onreadystate: mem.u32(a + 48)?,
        flags,
    };
    Ok((req, attrs))
}

fn set_u64(mem: crate::mem::Mem, addr: u32, v: u64) -> wasmtime::Result<()> {
    mem.set_u64(addr, v)
}

/// The glue's `pr()`: copy the response into the fetch struct.
fn write_response(
    store: &mut impl AsContextMut<Data = Ctx>,
    f: u32,
    flags: u32,
    resp: &Response,
    sync: bool,
) -> wasmtime::Result<()> {
    let mem = store.as_context_mut().data().rt.mem;
    let mut ptr = 0;
    let mut n = 0u64;
    if flags & LOAD_TO_MEMORY != 0 && mem.u32(f + 12)? == 0 && !resp.body.is_empty() {
        n = resp.body.len() as u64;
        ptr = host_realloc(store, 0, u32::try_from(n)?)?;
        mem.write_bytes(ptr, &resp.body)?;
    }
    mem.set_u32(f + 12, ptr)?;
    set_u64(mem, f + 16, n)?;
    set_u64(mem, f + 24, 0)?;
    if !resp.body.is_empty() {
        set_u64(mem, f + 32, resp.body.len() as u64)?;
    }
    mem.set_u16(f + 40, 4)?;
    mem.set_u16(f + 42, resp.status)?;
    if !resp.status_text.is_empty() {
        mem.write_cstr(f + 44, &resp.status_text, 64)?;
    }
    if sync {
        let u = host_alloc_cstr(store, &resp.final_url)?;
        mem.set_u32(f + 200, u)?;
    }
    Ok(())
}

fn callback(
    store: &mut impl AsContextMut<Data = Ctx>,
    fp: u32,
    f: u32,
    what: &str,
) -> wasmtime::Result<()> {
    if fp == 0 {
        return Ok(());
    }
    let r = call_indirect_typed::<u32, ()>(store, fp, f);
    handle_call(store, what, r).map(|_| ())
}

/// Deliver a finished request: the XHR `readystatechange`/`progress`/`load`|`error` sequence.
fn complete(
    store: &mut impl AsContextMut<Data = Ctx>,
    id: u32,
    f: u32,
    attrs: &Attrs,
    result: wasmtime::Result<Response>,
) -> wasmtime::Result<()> {
    let rt = store.as_context_mut().data().rt;
    if !rt.fetches.alive(id) {
        return Ok(()); // freed (aborted) while in flight
    }
    let mem = rt.mem;
    let sync = attrs.flags & SYNCHRONOUS != 0;
    let resp = match result {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!("fetch failed: {e:#}");
            let empty = Response::default();
            write_response(store, f, attrs.flags, &empty, sync)?;
            mem.set_u16(f + 42, 0)?;
            return callback(store, attrs.onerror, f, "fetch onerror");
        }
    };
    crate::timeline::http_done(resp.body.len());
    if let Some(rec) = Runtime::lock(&rt.fetches.live).get_mut(&id) {
        rec.headers = resp.header_block();
    }
    if !sync {
        // readyState 2 (HEADERS_RECEIVED): status and responseURL.
        mem.set_u16(f + 40, 2)?;
        mem.set_u16(f + 42, resp.status)?;
        if !resp.final_url.is_empty() {
            let u = host_alloc_cstr(store, &resp.final_url)?;
            mem.set_u32(f + 200, u)?;
        }
        callback(store, attrs.onreadystate, f, "fetch onreadystatechange")?;
    }
    if attrs.flags & STREAM_DATA != 0 && attrs.flags & LOAD_TO_MEMORY != 0 && attrs.onprogress != 0
    {
        // One progress event carrying the whole body.
        let n = resp.body.len();
        let p = if n > 0 {
            let old = mem.u32(f + 12)?;
            let p = host_realloc(store, old, u32::try_from(n)?)?;
            mem.write_bytes(p, &resp.body)?;
            p
        } else {
            0
        };
        mem.set_u32(f + 12, p)?;
        set_u64(mem, f + 16, n as u64)?;
        set_u64(mem, f + 24, 0)?;
        set_u64(mem, f + 32, n as u64)?;
        mem.set_u16(f + 40, 3)?;
        mem.set_u16(f + 42, resp.status)?;
        callback(store, attrs.onprogress, f, "fetch onprogress")?;
    }
    if !sync {
        mem.set_u16(f + 40, 4)?;
        callback(store, attrs.onreadystate, f, "fetch onreadystatechange")?;
    }
    write_response(store, f, attrs.flags, &resp, sync)?;
    if (200..300).contains(&resp.status) {
        callback(store, attrs.onsuccess, f, "fetch onsuccess")
    } else {
        callback(store, attrs.onerror, f, "fetch onerror")
    }
}

/// Cache file for a URL under the engine's CDN base (VFS assets are immutable per version).
fn cdn_cache_path(rt: &Runtime, url: &str) -> Option<std::path::PathBuf> {
    let rel = url
        .strip_prefix(&rt.config.engine_base_url)?
        .strip_prefix('/')?;
    if rel.is_empty() || rel.contains("..") || rel.contains('?') {
        return None;
    }
    Some(rt.config.asset_dir.join(rel))
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(r, "emscripten_start_fetch", |c, f: u32| {
        let rt = c.data().rt;
        let (req, attrs) = read_request(rt, f)?;
        crate::timeline::http_started();
        let id = rt.fetches.alloc();
        rt.mem.set_u32(f, id)?;
        tracing::debug!(
            "[{}] fetch #{id} {} {}",
            c.data().name,
            req.method,
            redact_url(&req.url)
        );
        if attrs.flags & SYNCHRONOUS != 0 {
            let res = {
                let _span = tracing::trace_span!(target: "charon::prof", "sync_fetch").entered();
                rt.net.fetch_blocking(req)
            };
            return complete(&mut c, id, f, &attrs, res);
        }
        c.data().keepalive_add(1);
        let queue = c.data().queue.clone();
        rt.net.fetch_async(req, move |res| {
            queue.post(Box::new(move |store: &mut Store<Ctx>| {
                store.data().keepalive_add(-1);
                complete(store, id, f, &attrs, res)
            }));
        });
        Ok(())
    });
    imp!(r, "emscripten_fetch_free", |c, id: u32| {
        Runtime::lock(&c.data().rt.fetches.live).remove(&id);
        Ok(())
    });
    imp!(
        r,
        "_emscripten_fetch_get_response_headers_length",
        |c, id: u32| -> i32 {
            let rt = c.data().rt;
            let len = Runtime::lock(&rt.fetches.live)
                .get(&id)
                .map_or(0, |r| r.headers.len());
            Ok(i32::try_from(len)?)
        }
    );
    imp!(r, "_emscripten_fetch_get_response_headers", |c,
                                                       id: u32,
                                                       dst: u32,
                                                       size: u32|
     -> i32 {
        let rt = c.data().rt;
        let h = Runtime::lock(&rt.fetches.live)
            .get(&id)
            .map_or_else(String::new, |r| r.headers.clone());
        let n = rt.mem.write_cstr(dst, &h, size as usize)?;
        Ok(i32::try_from(n + 1)?)
    });
    imp!(r, "js_fetch_file", |c,
                              url: u32,
                              dst: u32,
                              size: u32|
     -> i32 {
        use std::io::Read as _;
        let rt = c.data().rt;
        let url = rt.mem.cstr(url)?;
        let path = cdn_cache_path(rt, &url);
        let t0 = crate::timeline::enabled().then(std::time::Instant::now);

        // Fast path: warm VFS cache hit — read directly into wasm memory on the calling thread
        // without bouncing through Tokio, the blocking pool, a oneshot channel, or an extra Vec.
        if let Some(p) = &path
            && let Ok(mut file) = std::fs::File::open(p)
            && let Ok(meta) = file.metadata()
            && meta.len() == u64::from(size)
        {
            let _span = tracing::trace_span!(target: "charon::prof", "vfs_read").entered();
            let mut buf = [0u8; 16 * 1024];
            let mut off = 0u32;
            let mut ok = true;
            while off < size {
                let want = ((size - off) as usize).min(buf.len());
                if file.read_exact(&mut buf[..want]).is_ok() {
                    rt.mem.write_bytes(dst + off, &buf[..want])?;
                    off += want as u32;
                } else {
                    ok = false;
                    break;
                }
            }
            if ok {
                if let Some(t) = t0 {
                    crate::timeline::vfs_read(false, size as usize, t.elapsed());
                }
                return Ok(0);
            }
        }

        let net = rt.net.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let u = url.clone();
        net.handle().clone().spawn(async move {
            let _ = tx.send(net.get_cached(&u, path).await);
        });
        let result = {
            let _span = tracing::trace_span!(target: "charon::prof", "vfs_read").entered();
            rx.blocking_recv()?
        };
        if let Some(t) = t0 {
            let bytes = result.as_ref().map_or(0, Vec::len);
            crate::timeline::vfs_read(true, bytes, t.elapsed());
        }
        match result {
            Ok(data) if data.len() == size as usize => {
                rt.mem.write_bytes(dst, &data)?;
                Ok(0)
            }
            Ok(data) => {
                tracing::warn!(
                    "[FS] size mismatch for {url}: expected={size} got={}",
                    data.len()
                );
                Ok(-1)
            }
            Err(e) => {
                tracing::warn!("[FS] fetch failed: {url}: {e:#}");
                Ok(-1)
            }
        }
    });
    Ok(())
}
