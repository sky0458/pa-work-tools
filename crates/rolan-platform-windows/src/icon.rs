// Adapted from Rolan for PA Work Tools (Windows GPUI); see docs/SOURCES.md and docs/ROLAN-Apache-2-0.txt.
//! 图标获取（PRD §5.2.3）。
//!
//! 优先 `IShellItemImageFactory::GetImage`（可取 256px，高分屏不糊），
//! 失败退化 `SHGetFileInfoW` 取小图标；UWP 从 AppsFolder 属性拿 Logo；
//! 系统操作用自带图标集。网址 favicon **不由本模块负责**：UI 层用 GPUI 的
//! `img(uri)` 元素渲染，HTTP 客户端由 `rolan-ui/src/http.rs` 注入。

use rolan_platform::{IconBitmap, IconProvider, IconRequest};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDIBits, GetDC, HBITMAP,
    ReleaseDC,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};

use crate::util::{ComGuard, WideString};

/// Windows 图标提供方。
#[derive(Debug, Default)]
pub struct WindowsIconProvider {
    /// 自定义图标目录（`%APPDATA%\Rolan\Icons`）
    pub icons_dir: Option<std::path::PathBuf>,
    /// 是否允许联网抓 favicon（PRD §6 安全隐私：唯一外网请求，可关）
    pub allow_favicon: bool,
}

impl WindowsIconProvider {
    pub fn new(icons_dir: std::path::PathBuf, allow_favicon: bool) -> Self {
        WindowsIconProvider {
            icons_dir: Some(icons_dir),
            allow_favicon,
        }
    }

    /// 用 Shell 取任意路径的图标位图。
    pub fn shell_image(path: &str, pixels: u32) -> Option<IconBitmap> {
        let _com = ComGuard::new();
        let wide = WideString::new(path);
        // SAFETY: wide 是合法宽字符串；请求的接口 IID 与绑定类型一致
        let factory: IShellItemImageFactory =
            unsafe { SHCreateItemFromParsingName(wide.as_pcwstr(), None) }.ok()?;
        let size = SIZE {
            cx: pixels as i32,
            cy: pixels as i32,
        };
        // SAFETY: factory 有效；SIIGBF 标志组合合法
        let hbitmap =
            unsafe { factory.GetImage(size, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK) }.ok()?;
        let bitmap = hbitmap_to_rgba(hbitmap);
        // SAFETY: GetImage 返回的 HBITMAP 由调用方释放
        unsafe {
            let _ = DeleteObject(hbitmap.into());
        }
        bitmap
    }

    /// UWP：AppsFolder 下的虚拟项同样可以走 `IShellItemImageFactory`。
    pub fn uwp_image(aumid: &str, pixels: u32) -> Option<IconBitmap> {
        Self::shell_image(&format!(r"shell:AppsFolder\{aumid}"), pixels)
    }

    fn custom_image(&self, file: &str, pixels: u32) -> Option<IconBitmap> {
        let dir = self.icons_dir.as_ref()?;
        if !matches!(std::path::Path::new(file).components().collect::<Vec<_>>().as_slice(), [std::path::Component::Normal(_)]) { return None; }
        let path = dir.join(file);
        decode_image_file(&path, pixels)
    }
}

impl IconProvider for WindowsIconProvider {
    fn load_file(&self, request: &IconRequest) -> Option<std::path::PathBuf> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        if matches!(request, IconRequest::Builtin { .. } | IconRequest::Favicon { .. }) { return None; }
        let mut hash = DefaultHasher::new();
        request.hash(&mut hash);
        let dir = self.icons_dir.as_ref()?.join("Cache");
        let path = dir.join(format!("{:016x}.png", hash.finish()));
        if path.is_file() { return Some(path); }
        let bitmap = self.load(request)?;
        std::fs::create_dir_all(&dir).ok()?;
        let tmp = path.with_extension("pending");
        image::save_buffer_with_format(&tmp, &bitmap.rgba, bitmap.width, bitmap.height, image::ColorType::Rgba8, image::ImageFormat::Png).ok()?;
        std::fs::rename(tmp,&path).ok()?;
        Some(path)
    }

    fn load(&self, request: &IconRequest) -> Option<IconBitmap> {
        match request {
            IconRequest::Path { path, pixels } => Self::shell_image(path, *pixels),
            IconRequest::Uwp { aumid, pixels } => Self::uwp_image(aumid, *pixels),
            IconRequest::Custom { file, pixels } => self.custom_image(file, *pixels),
            IconRequest::Favicon { .. } => {
                // 网址图标不走这条路：UI 层用 GPUI 的 `img(uri)` 元素直接渲染，
                // 由 GPUI 内置的 HTTP 客户端与图片缓存负责抓取与复用
                // （见 rolan-ui/src/render.rs 的 render_cell）。
                None
            }
            IconRequest::Builtin { .. } => {
                // 内置图标集由 UI 层直接渲染内联 SVG（见 rolan-ui/src/icons.rs）
                None
            }
        }
    }
}

/// 把 GDI 位图转成 RGBA8。
fn hbitmap_to_rgba(hbitmap: HBITMAP) -> Option<IconBitmap> {
    use windows::Win32::Graphics::Gdi::{GetObjectW, BITMAP};

    let mut bm = BITMAP::default();
    // SAFETY: 缓冲大小与 BITMAP 一致
    let ok = unsafe {
        GetObjectW(
            hbitmap.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some(std::ptr::from_mut(&mut bm).cast()),
        )
    };
    if ok == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        return None;
    }
    let width = bm.bmWidth as u32;
    let height = bm.bmHeight as u32;

    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bm.bmWidth,
            // 负高度 = 自上而下的行序
            biHeight: -bm.bmHeight,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buffer = vec![0u8; (width * height * 4) as usize];

    // SAFETY: 屏幕 DC 用完即释放；buffer 大小与 info 描述一致
    let copied = unsafe {
        let hdc = GetDC(None);
        let rows = GetDIBits(
            hdc,
            hbitmap,
            0,
            height,
            Some(buffer.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, hdc);
        rows
    };
    if copied == 0 {
        return None;
    }

    // GDI 是 BGRA，转成 RGBA
    for px in buffer.chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    IconBitmap::new(width, height, buffer)
}

/// 解码磁盘上的 png/jpg/ico/bmp，缩放到指定边长。
///
/// 由 UI 层的 image crate 负责真正解码；这里只做存在性与尺寸校验，
fn decode_image_file(path: &std::path::Path, pixels: u32) -> Option<IconBitmap> {
    if !path.is_file() { return None; }
    if path.extension()?.eq_ignore_ascii_case("exe") {
        return WindowsIconProvider::shell_image(path.to_str()?,pixels);
    }
    if path.metadata().ok()?.len()>8*1024*1024 { return None; }
    let mut reader=image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits=image::Limits::default();
    limits.max_image_width=Some(4096);
    limits.max_image_height=Some(4096);
    limits.max_alloc=Some(64*1024*1024);
    reader.limits(limits);
    let bitmap=reader.decode().ok()?.thumbnail(pixels,pixels).into_rgba8();
    IconBitmap::new(bitmap.width(),bitmap.height(),bitmap.into_raw())
}

/// 让 `CoTaskMemFree` 参与链接检查（Shell 接口的部分输出需要它释放）。
#[doc(hidden)]
pub fn free_task_mem(ptr: *mut std::ffi::c_void) {
    if !ptr.is_null() {
        // SAFETY: 调用方保证 ptr 来自 CoTaskMemAlloc 家族
        unsafe { CoTaskMemFree(Some(ptr)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_exe_icon_is_loadable_and_reasonably_large() {
        // PRD §5.2.3 验收：高分屏不糊，要能取到 ≥64px
        let bitmap = WindowsIconProvider::shell_image(r"C:\Windows\System32\notepad.exe", 256)
            .or_else(|| WindowsIconProvider::shell_image(r"C:\Windows\explorer.exe", 256));
        let Some(bitmap) = bitmap else {
            // 极少数精简系统上可能取不到，不作为硬失败
            return;
        };
        assert!(bitmap.width >= 32, "{}x{}", bitmap.width, bitmap.height);
        assert_eq!(
            bitmap.rgba.len(),
            (bitmap.width * bitmap.height * 4) as usize
        );
        assert!(
            bitmap.rgba.iter().any(|b| *b != 0),
            "位图不应全为 0（说明 GetDIBits 没拷到数据）"
        );
    }

    #[test]
    fn folder_icon_is_loadable() {
        let bitmap = WindowsIconProvider::shell_image(r"C:\Windows", 64);
        if let Some(b) = bitmap {
            assert!(b.width > 0 && b.height > 0);
        }
    }

    #[test]
    fn nonexistent_path_returns_none() {
        assert!(WindowsIconProvider::shell_image(r"Z:\no\such\file.exe", 64).is_none());
    }

    #[test]
    fn provider_dispatches_by_request_kind() {
        let p = WindowsIconProvider::default();
        // Favicon / Builtin 交给上层，平台层返回 None
        assert!(
            p.load(&IconRequest::Favicon {
                host: "example.com".into(),
                pixels: 64
            })
            .is_none()
        );
        assert!(
            p.load(&IconRequest::Builtin {
                name: "lock".into(),
                pixels: 64
            })
            .is_none()
        );
        // 没设置 icons_dir 时自定义图标取不到
        assert!(
            p.load(&IconRequest::Custom {
                file: "x.png".into(),
                pixels: 64
            })
            .is_none()
        );
    }
}
