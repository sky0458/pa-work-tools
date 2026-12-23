//! Bounded local static images only. Never hand an arbitrary Markdown URL to GPUI's HTTP loader.
use std::{collections::VecDeque, io::{Cursor, Write}, path::{Path, PathBuf}, sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}}};
use anyhow::{ensure, Result};
use gpui::{Image, ImageFormat as ClipboardFormat, RenderImage};
use image::{DynamicImage, ExtendedColorType, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits, RgbaImage};
use super::workspace::{asset_file, bounded_file, import_file, insert_asset, MAX_ASSET};

pub const THUMB_BUDGET: usize = 24 * 1024 * 1024;
const MAX_PIXELS: u64 = 12_000_000;
pub const MAX_DIB_BYTES: usize = MAX_PIXELS as usize * 4 + 16 * 1024;
const DECODE_ALLOC: u64 = 64 * 1024 * 1024;

#[derive(Clone)]
pub struct Picture {
    pub draw: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
}
impl Picture {
    pub fn new(image: DynamicImage) -> Self {
        let mut rgba = image.into_rgba8();
        let (width,height) = rgba.dimensions();
        for px in rgba.chunks_exact_mut(4) { px.swap(0,2); }
        Self { draw: Arc::new(RenderImage::new([image::Frame::new(rgba)])), width, height }
    }
    fn cost(&self) -> usize { (self.width as usize) * (self.height as usize) * 4 }
}

#[derive(Default)]
pub struct Cache {
    data: VecDeque<(String, Option<Picture>)>,
    bytes: usize,
}

impl Cache {
    pub fn get(&mut self, key: &str) -> Option<Option<Picture>> {
        let i = self.data.iter().position(|(id,_)| id == key)?;
        let item = self.data.remove(i)?;
        let value = item.1.clone();
        self.data.push_back(item);
        Some(value)
    }
    pub fn put(&mut self, key: String, value: Option<Picture>) {
        if let Some(i) = self.data.iter().position(|(old,_)| *old==key) {
            if let Some((_,Some(prior)))=self.data.remove(i) { self.bytes -= prior.cost(); }
        }
        let cost = value.as_ref().map_or(0, Picture::cost);
        if cost > THUMB_BUDGET { return; }
        while self.bytes + cost > THUMB_BUDGET || self.data.len() >= 96 {
            let Some((_, picture)) = self.data.pop_front() else { break; };
            self.bytes -= picture.as_ref().map_or(0, Picture::cost);
        }
        self.bytes += cost;
        self.data.push_back((key,value));
    }
}

fn decoder(bytes: &[u8]) -> Result<(DynamicImage, ImageFormat)> {
    ensure!(bytes.len() <= MAX_ASSET, "图片文件超过 16 MiB");
    let format = image::guess_format(bytes)?;
    ensure!(matches!(format, ImageFormat::Png | ImageFormat::Jpeg), "首版只支持 PNG 和 JPEG");
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut caps = Limits::default();
    caps.max_image_width = Some(8192);
    caps.max_image_height = Some(8192);
    caps.max_alloc = Some(DECODE_ALLOC);
    reader.limits(caps);
    let mut codec = reader.into_decoder()?;
    let (w,h) = codec.dimensions();
    ensure!(w > 0 && h > 0 && u64::from(w)*u64::from(h) <= MAX_PIXELS, "图片解码尺寸超过 1200 万像素");
    let orientation = codec.orientation()?;
    let mut decoded = DynamicImage::from_decoder(codec)?;
    decoded.apply_orientation(orientation);
    Ok((decoded,format))
}

pub fn thumbnail(root: &Path, target: &str, edge: u32) -> Result<Picture> {
    let bytes = bounded_file(&asset_file(root,target)?,MAX_ASSET)?;
    let (image,_) = decoder(&bytes)?;
    Ok(Picture::new(if image.width().max(image.height()) > edge {
        image.thumbnail(edge,edge)
    } else { image }))
}
pub fn original(root: &Path, target: &str) -> Result<Image> {
    let bytes = bounded_file(&asset_file(root,target)?,MAX_ASSET)?;
    let (_,format) = decoder(&bytes)?;
    let format = if format==ImageFormat::Png { ClipboardFormat::Png } else { ClipboardFormat::Jpeg };
    Ok(Image::from_bytes(format,bytes))
}

#[derive(Clone)]
pub struct Guard {
    stop: Arc<AtomicBool>,
    fence: Arc<AtomicU64>,
    epoch: u64,
}
impl Guard {
    pub fn new(fence: Arc<AtomicU64>) -> Self {
        let epoch = fence.load(Ordering::Acquire);
        Self { stop: Arc::new(AtomicBool::new(false)), fence, epoch }
    }
    pub fn current(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && self.fence.load(Ordering::Acquire) == self.epoch
    }
    pub fn stop(&self) { self.stop.store(true, Ordering::Release); }
    pub fn same(&self, other: &Self) -> bool { Arc::ptr_eq(&self.stop, &other.stop) }
}

pub struct Imported {
    pub target: String,
    pub thumb: Picture,
}

#[derive(Debug)]
struct AttachmentWrite;
impl std::fmt::Display for AttachmentWrite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("工作区附件无法保存")
    }
}
impl std::error::Error for AttachmentWrite {}

pub fn is_write_failure(e: &anyhow::Error) -> bool { e.is::<AttachmentWrite>() }

fn store_picture(root: &Path, bytes: &[u8], extension: &str, image: DynamicImage, guard: &Guard) -> Result<Imported> {
    let thumb = Picture::new(if image.width().max(image.height()) > 640 { image.thumbnail(640, 640) } else { image });
    ensure!(guard.current(), "附件导入已取消");
    let target = insert_asset(root, bytes, extension, || guard.current()).map_err(|_| AttachmentWrite)?;
    Ok(Imported { target, thumb })
}

pub fn import_original(root: &Path, bytes: &[u8], guard: &Guard) -> Result<Imported> {
    let (image, format) = decoder(bytes)?;
    store_picture(root, bytes, if format == ImageFormat::Png { "png" } else { "jpg" }, image, guard)
}

pub fn imports(root: &Path, paths: Vec<PathBuf>, guard: &Guard) -> (Vec<Imported>, usize) {
    let mut pictures = Vec::new();
    let mut failed = paths.len().saturating_sub(8);
    for path in paths.into_iter().take(8) {
        if !guard.current() { break; }
        let attempt = import_file(&path).and_then(|bytes| import_original(root, &bytes, guard));
        match attempt { Ok(picture) => pictures.push(picture), Err(_) => failed += 1 }
    }
    (pictures, failed)
}

pub fn dimensions(w: u32, h: u32) -> Result<()> {
    ensure!(w > 0 && h > 0 && w <= 8192 && h <= 8192 && u64::from(w) * u64::from(h) <= MAX_PIXELS,
        "图片像素超限");
    Ok(())
}

struct LimitedPng(Vec<u8>);
impl Write for LimitedPng {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if data.len() > MAX_ASSET - self.0.len() {
            return Err(std::io::Error::other("PNG 超过 16 MiB"));
        }
        self.0.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

pub fn import_rgba(root: &Path, image: RgbaImage, guard: &Guard) -> Result<Imported> {
    dimensions(image.width(), image.height())?;
    ensure!(guard.current(), "截图已取消");
    let mut encoded = LimitedPng(Vec::new());
    image::codecs::png::PngEncoder::new(&mut encoded)
        .write_image(image.as_raw(), image.width(), image.height(), ExtendedColorType::Rgba8)?;
    store_picture(root, &encoded.0, "png", DynamicImage::ImageRgba8(image), guard)
}

pub fn import_dib(root: &Path, dib: &[u8], guard: &Guard) -> Result<Imported> {
    import_rgba(root, decode_dib(dib)?, guard)
}

fn clipped_u32(data: &[u8], at: usize) -> Result<u32> {
    let bytes = data.get(at..at + 4).ok_or_else(|| anyhow::anyhow!("位图头不完整"))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

#[derive(Clone, Copy)]
struct Channel { mask: u32, shift: u32, maximum: u32 }
impl Channel {
    fn new(mask: u32) -> Result<Self> {
        ensure!(mask != 0, "位图色彩掩码为空");
        let shift = mask.trailing_zeros();
        let maximum = mask >> shift;
        ensure!(maximum & maximum.wrapping_add(1) == 0, "位图色彩掩码不连续");
        Ok(Self { mask, shift, maximum })
    }
    fn from(self, n: u32) -> u8 {
        let value = (self.mask & n) >> self.shift;
        if self.maximum == 255 { value as u8 }
        else { ((u64::from(value) * 255 + u64::from(self.maximum / 2)) / u64::from(self.maximum)) as u8 }
    }
}

/// A packed Windows DIB has no file header. In particular the unused byte of
/// legacy BI_RGB pixels is NOT alpha. Only a valid, non-overlapping channel
/// mask in a bitfields header may carry alpha; never guess it from the pixels.
fn decode_dib(data: &[u8]) -> Result<RgbaImage> {
    ensure!(data.len() >= 40 && data.len() <= MAX_DIB_BYTES, "位图大小无效");
    let header = clipped_u32(data, 0)? as usize;
    ensure!(matches!(header, 40 | 52 | 56 | 108 | 124) && header <= data.len(), "不支持此位图头");
    let width = clipped_u32(data, 4)? as i32;
    let height = clipped_u32(data, 8)? as i32;
    ensure!(width > 0, "位图宽度无效");
    let w = width as u32;
    let h = height.unsigned_abs();
    dimensions(w, h)?;
    let planes = u16::from_le_bytes([data[12], data[13]]);
    let bpp = u16::from_le_bytes([data[14], data[15]]) as usize;
    let compression = clipped_u32(data, 16)?;
    ensure!(planes == 1 && (compression == 0 && matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32)
        || matches!(compression, 3 | 6) && matches!(bpp, 16 | 32)), "不支持此位图编码");

    let colors = clipped_u32(data, 32)? as usize;
    let palette_size = if bpp <= 8 {
        let max = 1usize << bpp;
        ensure!(colors <= max, "位图调色板无效");
        if colors == 0 { max } else { colors }
    } else {
        ensure!(colors <= 256, "位图调色板无效");
        colors
    };
    let extra = if header == 40 && compression == 3 { 12 }
        else if header == 40 && compression == 6 { 16 } else { 0 };
    let palette_at = header + extra;
    let offset = palette_at + palette_size * 4;
    let stride = (w as usize * bpp).div_ceil(32) * 4;
    let end = offset + stride * h as usize;
    ensure!(end <= data.len(), "位图像素不完整");
    if header == 124 {
        // Packed DIB profiles, if any, follow the bits. Never resolve a
        // linked profile on disk or treat bytes from a profile as pixels.
        let profile = clipped_u32(data, 112)? as usize;
        let size = clipped_u32(data, 116)? as usize;
        ensure!(size == 0 || profile >= end && profile.checked_add(size).is_some_and(|n| n <= data.len()),
            "位图颜色配置位置无效");
    }

    let mask = if bpp == 16 || compression != 0 {
        let (r, g, b, a) = if compression == 0 { (0x7c00, 0x03e0, 0x001f, 0) }
            else {
                let a = if header >= 56 || compression == 6 && header == 40 { clipped_u32(data, 52)? } else { 0 };
                ensure!(compression != 6 || a != 0, "位图透明度掩码缺失");
                (clipped_u32(data, 40)?, clipped_u32(data, 44)?, clipped_u32(data, 48)?, a)
            };
        ensure!(r & g == 0 && r & b == 0 && g & b == 0 && (r | g | b) & a == 0
            && (bpp == 32 || (r | g | b | a) <= 0xffff), "位图色彩掩码重叠或超限");
        Some((Channel::new(r)?, Channel::new(g)?, Channel::new(b)?, if a != 0 { Some(Channel::new(a)?) } else { None }))
    } else { None };

    let mut rgba = Vec::new();
    rgba.try_reserve_exact(w as usize * h as usize * 4)?;
    for y in 0..h as usize {
        let sy = if height < 0 { y } else { h as usize - 1 - y };
        let row = &data[offset + sy * stride..offset + (sy + 1) * stride];
        if let Some((r, g, b, a)) = mask {
            for pixel in row.chunks_exact(bpp / 8).take(w as usize) {
                let n = if bpp == 16 { u32::from(u16::from_le_bytes([pixel[0], pixel[1]])) }
                    else { u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel[3]]) };
                rgba.extend_from_slice(&[r.from(n), g.from(n), b.from(n), a.map_or(255, |alpha| alpha.from(n))]);
            }
        } else if bpp >= 24 {
            for bgr in row.chunks_exact(bpp / 8).take(w as usize) {
                rgba.extend_from_slice(&[bgr[2], bgr[1], bgr[0], 255]);
            }
        } else {
            for x in 0..w as usize {
                let i = match bpp {
                    1 => (row[x / 8] >> (7 - x % 8)) & 1,
                    4 => (row[x / 2] >> (4 * (1 - x % 2))) & 15,
                    _ => row[x],
                } as usize;
                ensure!(i < palette_size, "位图调色板索引越界");
                let at = palette_at + i * 4;
                rgba.extend_from_slice(&[data[at + 2], data[at + 1], data[at], 255]);
            }
        }
    }
    RgbaImage::from_raw(w, h, rgba).ok_or_else(|| anyhow::anyhow!("位图大小无效"))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packed(header: usize, w: i32, h: i32, bpp: u16, code: u32, rgba: &[u8]) -> Vec<u8> {
        let mut bits = vec![0; header];
        bits[0..4].copy_from_slice(&(header as u32).to_le_bytes());
        bits[4..8].copy_from_slice(&w.to_le_bytes());
        bits[8..12].copy_from_slice(&h.to_le_bytes());
        bits[12..14].copy_from_slice(&1u16.to_le_bytes());
        bits[14..16].copy_from_slice(&bpp.to_le_bytes());
        bits[16..20].copy_from_slice(&code.to_le_bytes());
        if header >= 56 && code == 3 {
            for (pos, mask) in [0x00ff0000u32, 0x0000ff00, 0x000000ff, 0xff000000].into_iter().enumerate() {
                let at = 40 + pos * 4;
                bits[at..at + 4].copy_from_slice(&mask.to_le_bytes());
            }
        }
        bits.extend_from_slice(rgba);
        bits
    }

    #[test]
    fn plain_bgr_padding_and_rows_and_explicit_v5_alpha() {
        let bgr = packed(40, 1, 2, 24, 0, &[10,20,30,0, 40,50,60,0]);
        let legacy = decode_dib(&bgr).unwrap();
        assert_eq!(legacy.as_raw(), &[60,50,40,255, 30,20,10,255]);
        let bgrx = packed(40, 1, -1, 32, 0, &[5,10,70,33]);
        assert_eq!(decode_dib(&bgrx).unwrap().as_raw(), &[70,10,5,255]);
        let alpha = packed(124, 2, -1, 32, 3, &[1,2,70,0, 3,4,90,127]);
        assert_eq!(decode_dib(&alpha).unwrap().as_raw(), &[70,2,1,0, 90,4,3,127]);
        let mut overlapping = alpha.clone();
        overlapping[52..56].copy_from_slice(&0xffu32.to_le_bytes());
        assert!(decode_dib(&overlapping).is_err());
        assert!(decode_dib(&alpha[..alpha.len()-1]).is_err());
        assert!(decode_dib(&packed(40, 8192, 8192, 32, 0, &[])).is_err());
        assert!(decode_dib(&packed(40, 1, i32::MIN, 32, 0, &[])).is_err());
    }

    #[test]
    fn deduplicate_exact_bytes_and_never_publish_when_fenced_or_conflicting() {
        let scratch=tempfile::tempdir().unwrap();
        let one=super::super::workspace::Workspace::create(scratch.path().join("one")).unwrap();
        let two=super::super::workspace::Workspace::create(scratch.path().join("two")).unwrap();
        let fence=Arc::new(AtomicU64::new(4));
        let guard=Guard::new(fence.clone());
        let mut png=Cursor::new(Vec::new());
        DynamicImage::new_rgba8(10, 8).write_to(&mut png,ImageFormat::Png).unwrap();
        let bytes=png.into_inner();
        let source_path=scratch.path().join("example.png");
        std::fs::write(&source_path,&bytes).unwrap();
        let first=import_original(&one.root,&bytes,&guard).unwrap().target;
        let also=imports(&one.root,vec![source_path],&guard);
        assert_eq!((also.0.len(),also.1),(1,0));
        assert_eq!(also.0[0].target,first);
        assert_eq!(std::fs::read_dir(one.root.join("assets")).unwrap().count(),1);
        fence.fetch_add(1,Ordering::Release);
        assert!(import_original(&two.root,&bytes,&guard).is_err());
        assert_eq!(std::fs::read_dir(two.root.join("assets")).unwrap().count(),0);
        let now=Guard::new(fence);
        assert_eq!(import_original(&two.root,&bytes,&now).unwrap().target,first);
        let destination=asset_file(&one.root,&first).unwrap();
        std::fs::write(&destination, b"not my file").unwrap();
        assert!(import_original(&one.root,&bytes,&now).is_err());
        assert_eq!(std::fs::read(destination).unwrap(), b"not my file");
    }

    #[test]
    fn smaller_preview_and_exact_original_copy() {
        let scratch=tempfile::tempdir().unwrap();
        let workspace=super::super::workspace::Workspace::create(scratch.path().join("images")).unwrap();
        let mut png=Cursor::new(Vec::new());
        DynamicImage::new_rgba8(96,48).write_to(&mut png,ImageFormat::Png).unwrap();
        let original_bytes=png.into_inner();
        let guard=Guard::new(Arc::new(AtomicU64::new(0)));
        let relative=import_original(&workspace.root,&original_bytes,&guard).unwrap().target;
        assert!(relative.starts_with("../assets/"));
        let thumb=thumbnail(&workspace.root,&relative,32).unwrap();
        assert_eq!((thumb.width,thumb.height),(32,16));
        assert_eq!(original(&workspace.root,&relative).unwrap().bytes,original_bytes);
        assert!(thumbnail(&workspace.root,"https://example.invalid/not-a-local.png",32).is_err());
    }
}
