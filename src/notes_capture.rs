//! One explicit, rectangular Win32 screenshot. No clipboard, global hooks,
//! permanent windows or continuously captured frame; uses 1809-era USER/GDI.
use anyhow::{anyhow, ensure, Result};
use image::RgbaImage;
use std::{cell::RefCell, mem::size_of, ptr::null_mut, slice, sync::{
    OnceLock, atomic::{AtomicBool, Ordering},
}};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{Dwm::DwmFlush, Gdi::*},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE},
        WindowsAndMessaging::*},
};

const CLASS: &[u16] = &[
    80, 65, 87, 111, 114, 107, 84, 111, 111, 108, 115, 46, 78, 111, 116, 101, 115, 46,
    67, 97, 112, 116, 117, 114, 101, 0,
]; // PAWorkTools.Notes.Capture
static REGISTERED: OnceLock<bool> = OnceLock::new();
static FLIGHT: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Rect { l: i32, t: i32, r: i32, b: i32 }
impl Rect {
    fn between(a: POINT, b: POINT) -> Self {
        Self { l: a.x.min(b.x), t: a.y.min(b.y), r: a.x.max(b.x), b: a.y.max(b.y) }
    }
    fn selection(self, a: POINT, b: POINT) -> Self {
        let clamp = |p: POINT| POINT { x: p.x.clamp(self.l, self.r), y: p.y.clamp(self.t, self.b) };
        Self::between(clamp(a), clamp(b))
    }
    fn contains(self, rect: Self) -> bool {
        self.l <= rect.l && self.t <= rect.t && self.r >= rect.r && self.b >= rect.b
    }
    fn dimensions(self) -> Result<(u32, u32)> {
        Ok((u32::try_from(i64::from(self.r) - i64::from(self.l))?,
            u32::try_from(i64::from(self.b) - i64::from(self.t))?))
    }
}

#[derive(Clone, Copy)]
pub struct Selection { rect: Rect, desktop: Rect }

pub enum Decision { Cancelled, Invalid, Selected(Selection) }

pub struct Outcome {
    pub decision: Decision,
    restore_foreground: Option<usize>,
}
impl Outcome {
    pub fn can_return_focus(&self) -> bool {
        self.restore_foreground == Some(unsafe { GetForegroundWindow() } as usize)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Token(usize);

struct Permit;
impl Permit {
    fn acquire() -> Result<Self> {
        FLIGHT.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map(|_| Self).map_err(|_| anyhow!("已有截图正在处理"))
    }
}
impl Drop for Permit {
    fn drop(&mut self) { FLIGHT.store(false, Ordering::Release); }
}

pub struct Session {
    pub token: Token,
    pub result: async_channel::Receiver<Outcome>,
    // Kept through the background import, not just while the overlay is visible.
    _permit: Permit,
}

struct Overlay {
    token: Token,
    desktop: Rect,
    hint: POINT,
    start: Option<POINT>,
    rubber: Option<Rect>,
    ready: bool,
    sender: async_channel::Sender<Outcome>,
}
thread_local! { static LIVE: RefCell<Option<Overlay>> = const { RefCell::new(None) }; }

fn display() -> Option<Rect> {
    let l = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let t = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let w = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let h = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    if w <= 0 || h <= 0 { return None; }
    Some(Rect { l, t, r: l.checked_add(w)?, b: t.checked_add(h)? })
}

fn cursor() -> Option<POINT> {
    let mut p = POINT::default();
    (unsafe { GetPhysicalCursorPos(&mut p) } != 0).then_some(p)
}

fn get<R>(token: Token, f: impl FnOnce(&mut Overlay) -> R) -> Option<R> {
    LIVE.with(|slot| slot.borrow_mut().as_mut().filter(|state| state.token == token).map(f))
}

pub fn open(origin: u64) -> Result<Session> {
    let permit = Permit::acquire()?;
    let origin = origin as HWND;
    ensure!(!origin.is_null() && unsafe { GetForegroundWindow() == origin && IsWindowVisible(origin) != 0 },
        "请在当前便签窗口发起截图");
    let desktop = display().ok_or_else(|| anyhow!("没有可用显示器"))?;
    let (width, height) = desktop.dimensions()?;
    let instance = unsafe { GetModuleHandleW(null_mut()) };
    let ready = *REGISTERED.get_or_init(|| unsafe {
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: CLASS.as_ptr(),
            hCursor: LoadCursorW(null_mut(), IDC_CROSS), ..Default::default()
        }) != 0
    });
    ensure!(ready, "不能创建截图选区");
    let hwnd = unsafe {
        CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            CLASS.as_ptr(), CLASS.as_ptr(), WS_POPUP,
            desktop.l, desktop.t, i32::try_from(width)?, i32::try_from(height)?,
            null_mut(), null_mut(), instance, null_mut())
    };
    ensure!(!hwnd.is_null(), "不能创建截图选区");
    let token = Token(hwnd as usize);
    let hint = cursor().unwrap_or(POINT { x: desktop.l, y: desktop.t });
    let (sender, result) = async_channel::bounded(1);
    LIVE.with(|slot| *slot.borrow_mut() = Some(Overlay {
        token, desktop, hint, start: None, rubber: None, ready: false, sender,
    }));
    let became_visible = unsafe {
        SetLayeredWindowAttributes(hwnd, 0, 104, LWA_ALPHA) != 0
            && SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE) != 0
    };
    if became_visible && unsafe { GetForegroundWindow() } == origin {
        // This is the explicit click in the foreground note, never a retry
        // loop or an attempt to attach to another app's input queue.
        unsafe { SetForegroundWindow(hwnd); }
    }
    if !became_visible || unsafe { GetForegroundWindow() } != hwnd
        || get(token, |state| state.ready = true).is_none()
    {
        finish(token, Decision::Cancelled, false);
        anyhow::bail!("截图选区未取得焦点");
    }
    Ok(Session { token, result, _permit: permit })
}

pub fn cancel(token: Token) { finish(token, Decision::Cancelled, false); }

fn finish(token: Token, decision: Decision, return_focus: bool) {
    let Some(state) = LIVE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.as_ref().is_some_and(|s| s.token == token) { slot.take() } else { None }
    }) else { return; };
    let hwnd = token.0 as HWND;
    let had_focus = unsafe { GetForegroundWindow() == hwnd };
    unsafe {
        ShowWindow(hwnd, SW_HIDE);
        // Removing LIVE first distinguishes this normal release (including
        // reentrant WM_CAPTURECHANGED) from capture stolen during the drag.
        if GetCapture() == hwnd { ReleaseCapture(); }
        DestroyWindow(hwnd);
    }
    let restore_foreground = (had_focus && return_focus).then(|| unsafe { GetForegroundWindow() } as usize);
    // Flush the drawing batch and the compositor on the native overlay's
    // owner thread, after its HWND has been destroyed. A worker-side flush
    // alone cannot establish the overlay owner's hide/destroy boundary.
    // Only accepted captures pay this one present boundary; cancellation
    // remains immediate and the worker rechecks the capture guard/desktop.
    let decision=if matches!(&decision,Decision::Selected(_)) &&
        unsafe { GdiFlush()==0 || DwmFlush()<0 } { Decision::Invalid } else {decision};
    let _ = state.sender.try_send(Outcome { decision, restore_foreground });
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let token = Token(hwnd as usize);
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let geometry = get(token, |state| (state.desktop, state.hint, state.rubber));
            unsafe { paint(hwnd, geometry); }
            return 0;
        }
        WM_LBUTTONDOWN if get(token, |state| state.ready).unwrap_or(false) => {
            if let Some(position) = cursor() {
                // LIVE is not borrowed across USER32, which may reenter.
                unsafe { SetCapture(hwnd); }
                if unsafe { GetCapture() } != hwnd {
                    finish(token, Decision::Cancelled, false);
                } else {
                    get(token, |s| { s.start = Some(position); s.rubber = None; });
                }
            }
            return 0;
        }
        WM_MOUSEMOVE => {
            if let Some(position) = cursor() {
                let changed = get(token, |s| {
                    let Some(start) = s.start else { return false; };
                    let next = Some(s.desktop.selection(start, position));
                    if next == s.rubber { false } else { s.rubber = next; true }
                }).unwrap_or(false);
                if changed { unsafe { InvalidateRect(hwnd, null_mut(), 0); } }
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let selection = if unsafe { GetCapture() } == hwnd {
                cursor().and_then(|position| {
                    get(token, |state| state.start.map(|start| Selection {
                        rect: state.desktop.selection(start, position), desktop: state.desktop,
                    })).flatten()
                })
            } else { None };
            if let Some(selected) = selection {
                let decision = match selected.rect.dimensions() {
                    Ok((0, _)) | Ok((_, 0)) => Decision::Cancelled,
                    Ok((w, h)) if super::assets::dimensions(w, h).is_ok() => Decision::Selected(selected),
                    _ => Decision::Invalid,
                };
                finish(token, decision, true);
            }
            return 0;
        }
        WM_KEYDOWN | WM_SYSKEYDOWN if w == usize::from(VK_ESCAPE) => {
            finish(token, Decision::Cancelled, true); return 0;
        }
        WM_RBUTTONDOWN => { finish(token, Decision::Cancelled, true); return 0; }
        0x83d4 if w==0 && l==0 && super::native::fixture_opt_in()
            && get(token, |s| s.start.is_some()).unwrap_or(false) => {
            // Hosted fixture only: relinquish real capture on its owner
            // thread. USER32 must send WM_CAPTURECHANGED to the overlay.
            unsafe { ReleaseCapture(); }
            return 1;
        }
        WM_CANCELMODE | WM_DISPLAYCHANGE | WM_CLOSE => { cancel(token); return 0; }
        WM_CAPTURECHANGED if get(token, |s| s.start.is_some()).unwrap_or(false) => {
            cancel(token); return 0;
        }
        WM_ACTIVATE if (w & 0xffff) == 0 && get(token, |state| state.ready).unwrap_or(false) => {
            cancel(token); return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

unsafe fn paint(hwnd: HWND, scene: Option<(Rect, POINT, Option<Rect>)>) {
    let mut ps = PAINTSTRUCT::default();
    unsafe {
        let dc = BeginPaint(hwnd, &mut ps);
        if !dc.is_null() {
            FillRect(dc, &ps.rcPaint, GetStockObject(BLACK_BRUSH) as HBRUSH);
            if let Some((desktop, hint, marked)) = scene {
                let mut label = RECT { left: (hint.x - desktop.l - 68).max(10),
                    top: (hint.y - desktop.t + 24).min(desktop.b - desktop.t - 30).max(10),
                    right: desktop.r - desktop.l - 10, bottom: desktop.b - desktop.t - 6 };
                let text: Vec<_> = "框选后松开保存 · Esc 取消".encode_utf16().collect();
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, 0x00ff_ffff);
                DrawTextW(dc, text.as_ptr(), text.len() as i32, &mut label, DT_SINGLELINE | DT_NOPREFIX);
                if let Some(rect) = marked {
                    let r = RECT { left: rect.l - desktop.l, top: rect.t - desktop.t,
                        right: rect.r - desktop.l, bottom: rect.b - desktop.t };
                    FrameRect(dc, &r, GetStockObject(WHITE_BRUSH) as HBRUSH);
                }
            }
        }
        EndPaint(hwnd, &ps);
    }
}

struct Screen(HDC);
impl Drop for Screen {
    fn drop(&mut self) { unsafe { ReleaseDC(null_mut(), self.0); } }
}
struct MemoryDc(HDC);
impl Drop for MemoryDc {
    fn drop(&mut self) { unsafe { DeleteDC(self.0); } }
}
struct Bitmap(HBITMAP);
impl Drop for Bitmap {
    fn drop(&mut self) { unsafe { DeleteObject(self.0 as HGDIOBJ); } }
}

pub fn grab(selection: Selection, guard: &super::assets::Guard) -> Result<RgbaImage> {
    use super::assets::dimensions;
    let Selection { rect, desktop } = selection;
    ensure!(guard.current() && display() == Some(desktop) && desktop.contains(rect), "截图已取消或显示器已变化");
    let (width, height) = rect.dimensions()?;
    dimensions(width, height)?;
    let len = width as usize * height as usize * 4;
    unsafe {
        // Selection and the invoking note are not on screen. Wait for a
        // compositor boundary, not for an arbitrary sleep or any poll loop.
        ensure!(DwmFlush() >= 0 && guard.current() && display() == Some(desktop), "截图已取消或桌面不可用");
        let screen = Screen(GetDC(null_mut()));
        ensure!(!screen.0.is_null(), "无法读取当前桌面");
        let dc = MemoryDc(CreateCompatibleDC(screen.0));
        ensure!(!dc.0.is_null(), "无法创建截图画布");
        let config = BITMAPINFO { bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width as i32,
            biHeight: -(height as i32), biPlanes: 1, biBitCount: 32, biCompression: BI_RGB,
            ..Default::default()
        }, ..Default::default() };
        let mut pixels = null_mut();
        let bitmap = Bitmap(CreateDIBSection(dc.0, &config, DIB_RGB_COLORS, &mut pixels, null_mut(), 0));
        ensure!(!bitmap.0.is_null() && !pixels.is_null(), "无法分配截图像素");
        let previous = SelectObject(dc.0, bitmap.0 as HGDIOBJ);
        ensure!(!previous.is_null() && previous as isize != -1, "无法选用截图画布");
        let copied = BitBlt(dc.0, 0, 0, width as i32, height as i32, screen.0, rect.l, rect.t, SRCCOPY | CAPTUREBLT) != 0;
        let flushed = GdiFlush() != 0;
        SelectObject(dc.0, previous);
        ensure!(copied && flushed && guard.current(), "无法读取选区像素");
        let mut rgba = slice::from_raw_parts(pixels.cast::<u8>(), len).to_vec();
        for p in rgba.chunks_exact_mut(4) { p.swap(0, 2); p[3] = 255; }
        RgbaImage::from_raw(width, height, rgba).ok_or_else(|| anyhow!("截图像素无效"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_drag_and_negative_origin_preserve_physical_pixels() {
        let desktop = Rect { l: -2560, t: -1440, r: 3840, b: 2160 };
        let left = POINT { x: -2561, y: -940 };
        let right = POINT { x: 221, y: 77 };
        let clip = desktop.selection(right, left);
        assert_eq!(clip, Rect { l: -2560, t: -940, r: 221, b: 77 });
        assert_eq!(clip, desktop.selection(left, right));
        assert_eq!(clip.dimensions().unwrap(), (2781, 1017));
        assert!(desktop.contains(clip));
        assert!(!super::super::assets::dimensions(6400, 3600).is_ok());
    }
}
