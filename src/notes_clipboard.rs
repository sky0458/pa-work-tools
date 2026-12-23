//! Read a one-shot, bounded snapshot for an explicit Notes paste only. Never
//! sample the clipboard at startup, during paint, or after an unrelated change.
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null_mut, slice};
use windows_sys::Win32::{
    Foundation::{HANDLE, HGLOBAL},
    System::{
        DataExchange::{CloseClipboard, GetClipboardData, GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW},
        Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    },
    UI::Shell::DragQueryFileW,
};

use super::{assets::{self, Imported}, workspace::{MAX_ASSET, MAX_TEXT}};
use std::path::Path;

// Standard clipboard format identifiers in winuser.h.
const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
const CF_DIBV5: u32 = 17;
const MAX_PATH_UNITS: u32 = 32_767;
const MAX_FILES: u32 = 8;
const PNG: [u16; 4] = [80, 78, 71, 0];
const IMAGE_PNG: [u16; 10] = [105, 109, 97, 103, 101, 47, 112, 110, 103, 0];
const JFIF: [u16; 5] = [74, 70, 73, 70, 0];

pub enum Paste {
    Text(String),
    Pictures(Vec<Imported>, usize),
    Unavailable,
    Rejected,
    Empty,
}

struct Open;
impl Open {
    fn try_open() -> Option<Self> {
        (unsafe { OpenClipboard(null_mut()) } != 0).then(|| Self)
    }
}
impl Drop for Open {
    fn drop(&mut self) { unsafe { CloseClipboard(); } }
}

fn available(format: u32) -> bool {
    format != 0 && unsafe { IsClipboardFormatAvailable(format) } != 0
}

unsafe fn data(format: u32) -> Option<HANDLE> {
    let handle = unsafe { GetClipboardData(format) };
    (!handle.is_null()).then_some(handle)
}

fn bounded(format: u32, limit: usize) -> Option<Vec<u8>> {
    unsafe {
        let handle: HGLOBAL = data(format)?;
        let len = GlobalSize(handle);
        if len == 0 || len > limit { return None; }
        let addr = GlobalLock(handle).cast::<u8>();
        if addr.is_null() { return None; }
        let bytes = slice::from_raw_parts(addr, len).to_vec();
        GlobalUnlock(handle);
        Some(bytes)
    }
}

fn files() -> Option<(Vec<PathBuf>, usize)> {
    unsafe {
        let drop = data(CF_HDROP)?;
        let total = DragQueryFileW(drop, u32::MAX, null_mut(), 0);
        if total == 0 { return None; }
        let mut paths = Vec::new();
        let mut skipped = total.saturating_sub(MAX_FILES) as usize;
        for i in 0..total.min(MAX_FILES) {
            let len = DragQueryFileW(drop, i, null_mut(), 0);
            if len == 0 || len > MAX_PATH_UNITS { skipped += 1; continue; }
            let mut units = vec![0; len as usize + 1];
            if DragQueryFileW(drop, i, units.as_mut_ptr(), units.len() as u32) != len {
                skipped += 1; continue;
            }
            paths.push(PathBuf::from(OsString::from_wide(&units[..len as usize])));
        }
        Some((paths, skipped))
    }
}

fn text() -> Option<String> {
    let bytes = bounded(CF_UNICODETEXT, 2 * MAX_TEXT + 2)?;
    let units: Vec<_> = bytes.chunks_exact(2)
        .map(|unit| u16::from_le_bytes([unit[0], unit[1]])).take_while(|&n| n != 0).collect();
    let contents = String::from_utf16_lossy(&units);
    (!contents.is_empty()).then_some(contents)
}

/// GlobalSize may include allocation padding beyond the registered PNG
/// payload. Preserve the real image stream, not unrelated trailing bytes.
fn png_stream(bytes: &[u8]) -> Option<&[u8]> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") { return None; }
    let mut at = 8usize;
    while let Some(header) = bytes.get(at..at + 8) {
        let size = u32::from_be_bytes(header[..4].try_into().ok()?) as usize;
        let end = at.checked_add(12)?.checked_add(size)?;
        if end > bytes.len() { return None; }
        if &header[4..] == b"IEND" {
            return (size == 0).then(|| &bytes[..end]);
        }
        at = end;
    }
    None
}

pub fn sequence() -> u32 { unsafe { GetClipboardSequenceNumber() } }

pub fn paste(root: &Path, expected: u32, guard: &assets::Guard) -> Paste {
    let formats = unsafe {
        [
            (RegisterClipboardFormatW(PNG.as_ptr()), MAX_ASSET, false),
            (RegisterClipboardFormatW(IMAGE_PNG.as_ptr()), MAX_ASSET, false),
            (CF_DIBV5, assets::MAX_DIB_BYTES, true),
            (CF_DIB, assets::MAX_DIB_BYTES, true),
            (RegisterClipboardFormatW(JFIF.as_ptr()), MAX_ASSET, false),
        ]
    };
    let mut saw_picture = false;
    let mut stamp = expected;
    for (priority, (format, limit, dib)) in formats.into_iter().enumerate() {
        if !guard.current() { return Paste::Empty; }
        let Some(clipboard) = Open::try_open() else { return Paste::Unavailable; };
        if stamp == 0 || sequence() != stamp { return Paste::Unavailable; }
        if !available(format) { continue; }
        saw_picture = true;
        let bytes = bounded(format, limit);
        // Rendering a delayed format can bump the sequence while we own the
        // clipboard. The image variants must still all come from this copy.
        stamp = sequence();
        drop(clipboard);
        let Some(bytes) = bytes else { continue; };
        let result = if dib {
            assets::import_dib(root, &bytes, guard)
        } else {
            let stream = if priority < 2 {
                let Some(stream) = png_stream(&bytes) else { continue; };
                stream
            } else { &bytes };
            assets::import_original(root, stream, guard)
        };
        match result {
            Ok(image) => return Paste::Pictures(vec![image], 0),
            Err(e) if assets::is_write_failure(&e) => return Paste::Rejected,
            Err(_) => continue,
        }
    }
    let Some(clipboard) = Open::try_open() else { return Paste::Unavailable; };
    if sequence() != stamp || !guard.current() { return Paste::Unavailable; }
    if let Some((paths, skipped)) = available(CF_HDROP).then(files).flatten() {
        drop(clipboard);
        let (images, failed) = assets::imports(root, paths, guard);
        return Paste::Pictures(images, skipped + failed);
    }
    // Don't quietly insert a URL/title from a mixed but malformed image copy.
    if saw_picture { return Paste::Rejected; }
    if available(CF_UNICODETEXT) {
        return text().map(Paste::Text).unwrap_or(Paste::Empty);
    }
    Paste::Empty
}
