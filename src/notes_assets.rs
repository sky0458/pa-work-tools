//! Bounded local static images only. Never hand an arbitrary Markdown URL to GPUI's HTTP loader.
use std::{collections::VecDeque, io::Cursor, path::{Path, PathBuf}, sync::Arc};
use anyhow::{ensure, Result};
use gpui::{Image, ImageFormat as ClipboardFormat, RenderImage};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use super::workspace::{asset_file, bounded_file, insert_asset, MAX_ASSET};

pub const THUMB_BUDGET: usize = 24 * 1024 * 1024;
const MAX_PIXELS: u64 = 12_000_000;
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

pub fn import_bytes(root: &Path, bytes: &[u8]) -> Result<String> {
    let (_,format) = decoder(bytes)?;
    insert_asset(root,bytes,if format==ImageFormat::Png {"png"} else {"jpg"})
}

pub fn imports(root: &Path, paths: Vec<PathBuf>) -> (Vec<String>, usize) {
    let mut references = Vec::new();
    let mut failed = 0;
    for path in paths.into_iter().take(8) {
        let attempt = bounded_file(&path,MAX_ASSET).and_then(|bytes| import_bytes(root,&bytes));
        match attempt { Ok(path)=> references.push(path),Err(_)=>failed+=1 }
    }
    (references,failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smaller_preview_and_exact_original_copy() {
        let scratch=tempfile::tempdir().unwrap();
        let workspace=super::super::workspace::Workspace::create(scratch.path().join("images")).unwrap();
        let mut png=Cursor::new(Vec::new());
        DynamicImage::new_rgba8(96,48).write_to(&mut png,ImageFormat::Png).unwrap();
        let original_bytes=png.into_inner();
        let relative=import_bytes(&workspace.root,&original_bytes).unwrap();
        assert!(relative.starts_with("../assets/"));
        let thumb=thumbnail(&workspace.root,&relative,32).unwrap();
        assert_eq!((thumb.width,thumb.height),(32,16));
        assert_eq!(original(&workspace.root,&relative).unwrap().bytes,original_bytes);
        assert!(thumbnail(&workspace.root,"https://example.invalid/not-a-local.png",32).is_err());
    }
}
