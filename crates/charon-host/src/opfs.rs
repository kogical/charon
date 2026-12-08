//! The engine's OPFS asset cache (`rbx_opfs_*`), backed by a plain directory.
//!
//! Keys are `category/name`; the glue stores them as `rbx-storage-<category>/<name>` under the
//! OPFS root, and so do we, under `<cache>/opfs/`. All of these are JSPI imports in the browser;
//! here they are plain blocking file I/O on the calling thread.

use std::path::{Path, PathBuf};

use crate::imp;
use crate::imports::Reg;
use crate::runtime::{Ctx, host_alloc_bytes, host_free};

const PREFIX: &str = "rbx-storage-";

fn root(c: &Ctx) -> PathBuf {
    c.rt.config.cache_dir.join("opfs")
}

/// `category/name` → file path, rejecting anything that could escape the root.
fn key_path(c: &Ctx, key: &str) -> Option<PathBuf> {
    let (cat, name) = key.split_once('/')?;
    let bad = |s: &str| s.is_empty() || s == "." || s == ".." || s.contains(['/', '\\', '\0']);
    if bad(cat) || bad(name) {
        return None;
    }
    Some(root(c).join(format!("{PREFIX}{cat}")).join(name))
}

/// Non-empty files under every category: `(key, size)`.
fn all_files(root: &Path, only_cat: Option<&str>) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let Ok(dirs) = std::fs::read_dir(root) else {
        return out;
    };
    for d in dirs.flatten() {
        let dn = d.file_name().to_string_lossy().into_owned();
        let Some(cat) = dn.strip_prefix(PREFIX) else {
            continue;
        };
        if only_cat.is_some_and(|c| c != cat) {
            continue;
        }
        let Ok(files) = std::fs::read_dir(d.path()) else {
            continue;
        };
        for f in files.flatten() {
            let size = f.metadata().map_or(0, |m| m.len());
            if size > 0 && f.file_type().is_ok_and(|t| t.is_file()) {
                out.push((format!("{cat}/{}", f.file_name().to_string_lossy()), size));
            }
        }
    }
    out
}

/// The saved-settings line holding the in-game Maximum Frame Rate (`-1` is the default).
const FRAMERATE_CAP: &str = "<int name=\"FramerateCap\">";

/// Sets the in-game Maximum Frame Rate in the engine's saved settings under `<cache>/opfs/`,
/// before the engine reads them. The engine ignores `DFIntTaskSchedulerTargetFps` from local
/// overrides, so this is how a frame-rate target is set. A fresh cache has no saved settings
/// yet: the engine writes them on its first run, and the target applies from the next launch.
pub(crate) fn set_framerate_cap(cache_dir: &Path, fps: u32) {
    let root = cache_dir.join("opfs");
    let mut written = 0;
    for (key, size) in all_files(&root, None) {
        if size > 1 << 20 {
            continue;
        }
        let Some((cat, name)) = key.split_once('/') else {
            continue;
        };
        let path = root.join(format!("{PREFIX}{cat}")).join(name);
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some(start) = text.find(FRAMERATE_CAP).map(|i| i + FRAMERATE_CAP.len()) else {
            continue;
        };
        let Some(len) = text[start..].find('<') else {
            continue;
        };
        let patched = format!("{}{fps}{}", &text[..start], &text[start + len..]);
        if patched != text
            && let Err(e) = std::fs::write(&path, patched)
        {
            tracing::warn!("[Settings] could not write {}: {e}", path.display());
            continue;
        }
        written += 1;
    }
    if written == 0 {
        tracing::warn!(
            "[Settings] no saved settings yet; the {fps} FPS target applies from the next launch"
        );
    } else {
        tracing::info!("[Settings] Maximum Frame Rate set to {fps}");
    }
}

pub(crate) fn register(r: &mut Reg<'_>) -> wasmtime::Result<()> {
    imp!(
        r,
        "rbx_opfs_install_helpers",
        |c, _cache: i32, _pct: i32, _sync: i32| {
            let _ = std::fs::create_dir_all(root(c.data()));
            Ok(())
        }
    );
    imp!(r, "__asyncjs__rbx_opfs_file_size", |c, key: u32| -> i32 {
        let key = c.data().rt.mem.cstr(key)?;
        let size = key_path(c.data(), &key)
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(0, |m| m.len());
        Ok(i32::try_from(size).unwrap_or(i32::MAX))
    });
    imp!(r, "__asyncjs__rbx_opfs_contains", |c, key: u32| -> i32 {
        let key = c.data().rt.mem.cstr(key)?;
        let size = key_path(c.data(), &key)
            .and_then(|p| std::fs::metadata(p).ok())
            .map_or(0, |m| m.len());
        Ok(i32::from(size > 0))
    });
    imp!(r, "__asyncjs__rbx_opfs_get_buffer", |c,
                                               key: u32,
                                               dst: u32,
                                               cap: i32|
     -> i32 {
        use std::io::Read as _;
        if cap <= 0 {
            return Ok(0);
        }
        let key = c.data().rt.mem.cstr(key)?;
        let Some(mut file) = key_path(c.data(), &key).and_then(|p| std::fs::File::open(p).ok())
        else {
            return Ok(-1);
        };
        let mut buf = [0u8; 16 * 1024];
        let mut written = 0usize;
        let limit = cap as usize;
        while written < limit {
            let want = (limit - written).min(buf.len());
            match file.read(&mut buf[..want]) {
                Ok(0) => break,
                Ok(n) => {
                    c.data()
                        .rt
                        .mem
                        .write_bytes(dst + written as u32, &buf[..n])?;
                    written += n;
                }
                Err(_) => return Ok(-1),
            }
        }
        Ok(i32::try_from(written)?)
    });
    imp!(r, "__asyncjs__rbx_opfs_get_buffer_offset", |c,
                                                      key: u32,
                                                      dst: u32,
                                                      cap: i32,
                                                      off: i32,
                                                      len: i32|
     -> i32 {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let want_total = cap.min(len);
        if want_total <= 0 {
            return Ok(0);
        }
        let key = c.data().rt.mem.cstr(key)?;
        let Some(mut file) = key_path(c.data(), &key).and_then(|p| std::fs::File::open(p).ok())
        else {
            return Ok(-1);
        };
        let off = u64::try_from(off.max(0)).unwrap_or(0);
        if file.seek(SeekFrom::Start(off)).is_err() {
            return Ok(0);
        }
        let mut buf = [0u8; 16 * 1024];
        let mut written = 0usize;
        let limit = want_total as usize;
        while written < limit {
            let want = (limit - written).min(buf.len());
            match file.read(&mut buf[..want]) {
                Ok(0) => break,
                Ok(n) => {
                    c.data()
                        .rt
                        .mem
                        .write_bytes(dst + written as u32, &buf[..n])?;
                    written += n;
                }
                Err(_) => return Ok(-1),
            }
        }
        Ok(i32::try_from(written)?)
    });
    imp!(r, "__asyncjs__rbx_opfs_get", |c,
                                        key: u32,
                                        out_len: u32|
     -> i32 {
        let mem = c.data().rt.mem;
        mem.set_i32(out_len, 0)?;
        let key = mem.cstr(key)?;
        let Some(data) = key_path(c.data(), &key).and_then(|p| std::fs::read(p).ok()) else {
            return Ok(0);
        };
        if data.is_empty() {
            return Ok(0);
        }
        let p = host_alloc_bytes(&mut c, &data)?;
        mem.set_i32(out_len, i32::try_from(data.len())?)?;
        Ok(p as i32)
    });
    imp!(r, "__asyncjs__rbx_opfs_get_offset", |c,
                                               key: u32,
                                               out_len: u32,
                                               off: i32,
                                               len: i32|
     -> i32 {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let mem = c.data().rt.mem;
        mem.set_i32(out_len, 0)?;
        if len <= 0 {
            return Ok(0);
        }
        let key = mem.cstr(key)?;
        let Some(mut file) = key_path(c.data(), &key).and_then(|p| std::fs::File::open(p).ok())
        else {
            return Ok(0);
        };
        let off = u64::try_from(off.max(0)).unwrap_or(0);
        let file_len = file.metadata().map_or(0, |m| m.len());
        if off >= file_len || file.seek(SeekFrom::Start(off)).is_err() {
            return Ok(0);
        }
        let want = (file_len - off).min(len as u64) as usize;
        let mut data = Vec::with_capacity(want);
        if file.take(want as u64).read_to_end(&mut data).is_err() || data.is_empty() {
            return Ok(0);
        }
        let p = host_alloc_bytes(&mut c, &data)?;
        mem.set_i32(out_len, i32::try_from(data.len())?)?;
        Ok(p as i32)
    });
    imp!(r, "__asyncjs__rbx_opfs_set", |c,
                                        key: u32,
                                        data: u32,
                                        len: i32|
     -> i32 {
        if len <= 0 || data == 0 {
            return Ok(0);
        }
        let mem = c.data().rt.mem;
        let key = mem.cstr(key)?;
        let Some(path) = key_path(c.data(), &key) else {
            return Ok(0);
        };
        let bytes = mem.read_bytes(data, len as usize)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("charon-tmp");
        match std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &path)) {
            Ok(()) => Ok(1),
            Err(e) => {
                tracing::warn!("rbx_opfs_set failed: {e}");
                Ok(0)
            }
        }
    });
    imp!(r, "__asyncjs__rbx_opfs_remove", |c, key: u32| -> i32 {
        let key = c.data().rt.mem.cstr(key)?;
        Ok(i32::from(
            key_path(c.data(), &key).is_some_and(|p| std::fs::remove_file(p).is_ok()),
        ))
    });
    imp!(r, "__asyncjs__rbx_opfs_remove_batch", |c,
                                                 keys: u32|
     -> i32 {
        let keys = c.data().rt.mem.cstr(keys)?;
        let n = keys
            .split('\n')
            .filter(|k| !k.is_empty())
            .filter(|k| key_path(c.data(), k).is_some_and(|p| std::fs::remove_file(p).is_ok()))
            .count();
        Ok(i32::try_from(n)?)
    });
    imp!(r, "__asyncjs__rbx_opfs_clear", |c| -> i32 {
        let root = root(c.data());
        if let Ok(dirs) = std::fs::read_dir(&root) {
            for d in dirs.flatten() {
                if d.file_name().to_string_lossy().starts_with(PREFIX) {
                    let _ = std::fs::remove_dir_all(d.path());
                }
            }
        }
        Ok(1)
    });
    imp!(r, "__asyncjs__rbx_opfs_delete_old_cache", |c| -> i32 {
        let _ = std::fs::remove_dir_all(root(c.data()).join("rbx-storage"));
        Ok(1)
    });
    // list / list_sized / category_list return a malloc'd newline-joined string.
    imp!(r, "__asyncjs__rbx_opfs_list", |c,
                                         total: u32,
                                         count: u32|
     -> i32 {
        let mem = c.data().rt.mem;
        mem.set_f64(total, 0.0)?;
        mem.set_i32(count, 0)?;
        let files = all_files(&root(c.data()), None);
        if files.is_empty() {
            return Ok(0);
        }
        let s = files
            .iter()
            .map(|f| f.0.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        let p = host_alloc_bytes(&mut c, format!("{s}\0").as_bytes())?;
        mem.set_f64(total, files.iter().map(|f| f.1 as f64).sum())?;
        mem.set_i32(count, i32::try_from(files.len())?)?;
        Ok(p as i32)
    });
    imp!(r, "__asyncjs__rbx_opfs_list_sized", |c,
                                               total: u32,
                                               count: u32|
     -> i32 {
        let mem = c.data().rt.mem;
        mem.set_f64(total, 0.0)?;
        mem.set_i32(count, 0)?;
        let files = all_files(&root(c.data()), None);
        if files.is_empty() {
            return Ok(0);
        }
        let s = files
            .iter()
            .map(|(k, n)| format!("{n}\t{k}"))
            .collect::<Vec<_>>()
            .join("\n");
        let p = host_alloc_bytes(&mut c, format!("{s}\0").as_bytes())?;
        mem.set_f64(total, files.iter().map(|f| f.1 as f64).sum())?;
        mem.set_i32(count, i32::try_from(files.len())?)?;
        Ok(p as i32)
    });
    imp!(r, "__asyncjs__rbx_opfs_category_list", |c,
                                                  cat: u32,
                                                  want_names: i32,
                                                  total: u32,
                                                  count: u32|
     -> i32 {
        let mem = c.data().rt.mem;
        mem.set_f64(total, 0.0)?;
        mem.set_i32(count, 0)?;
        let cat = mem.cstr(cat)?;
        let files = all_files(&root(c.data()), Some(&cat));
        mem.set_f64(total, files.iter().map(|f| f.1 as f64).sum())?;
        mem.set_i32(count, i32::try_from(files.len())?)?;
        if want_names == 0 || files.is_empty() {
            return Ok(0);
        }
        let s = files
            .iter()
            .map(|f| f.0.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        Ok(host_alloc_bytes(&mut c, format!("{s}\0").as_bytes())? as i32)
    });
    // Sync access handles: we have no handle cache, so "not cached" makes the engine use the
    // async path above.
    imp!(
        r,
        "__asyncjs__rbx_opfs_open",
        |_c, _key: u32, _no_sync: i32| { Ok(()) }
    );
    imp!(r, "rbx_opfs_close", |_c, _key: u32| { Ok(()) });
    imp!(r, "rbx_opfs_read_sync_if_cached", |_c,
                                             _key: u32,
                                             _dst: u32,
                                             _off: i32,
                                             _len: i32|
     -> i32 { Ok(-1) });
    imp!(r, "rbx_opfs_free", |c, p: u32| { host_free(&mut c, p) });
    Ok(())
}
