// Draw an original three-tile mark at build time; no platform icon packs or downloads.
use std::{fs, io::Write};

fn main() {
    println!("cargo:rerun-if-env-changed=GITHUB_SHA");
    if let Ok(rev) = std::env::var("GITHUB_SHA") {
        if matches!(rev.len(), 40 | 64) && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
            println!("cargo:rustc-env=PA_BUILD_REVISION={rev}");
        }
    }
    fs::create_dir_all("icons").unwrap();
    let side = 256;
    let mut pixels = Vec::with_capacity(side * side * 4);
    for row in 0..side {
        for col in 0..side {
            let (x, y) = (col as f64, row as f64);
            let inside = |x: f64, y: f64, w: f64, h: f64, r: f64| {
                (x.abs() - w + r).max(0.).powi(2) + (y.abs() - h + r).max(0.).powi(2) <= r * r
            };
            let rgba = if !inside(x - 127.5, y - 127.5, 127., 127., 59.) {
                [0u8; 4]
            } else if inside(x - 83., y - 127., 30., 74., 16.)
                || inside(x - 169., y - 83., 33., 30., 16.)
            {
                [246, 251, 255, 255]
            } else if inside(x - 169., y - 171., 33., 30., 16.) {
                [151, 247, 209, 255]
            } else {
                [
                    21,
                    72 + ((255 - row) / 4) as u8,
                    165 + ((255 - col) / 4) as u8,
                    255,
                ]
            };
            pixels.extend_from_slice(&rgba);
        }
    }
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, side as u32, side as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
    }
    fs::write("icons/icon.png", &png).unwrap();
    let mut ico = fs::File::create("icons/icon.ico").unwrap();
    let mut images = Vec::new();
    let mut offset = 6 + 16 * 5;
    ico.write_all(&[0,0,1,0,5,0]).unwrap();
    for n in [16,20,24,32,256] {
        let mut scaled = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let at = ((y * side / n) * side + x * side / n) * 4;
                scaled.extend_from_slice(&pixels[at..at+4]);
            }
        }
        let mut bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut bytes,n as u32,n as u32);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&scaled).unwrap();
        }
        ico.write_all(&[n as u8,n as u8,0,0,1,0,32,0]).unwrap();
        ico.write_all(&(bytes.len() as u32).to_le_bytes()).unwrap();
        ico.write_all(&(offset as u32).to_le_bytes()).unwrap();
        offset += bytes.len();
        images.push(bytes);
    }
    for bytes in images { ico.write_all(&bytes).unwrap(); }
    drop(ico);
    println!("cargo:rerun-if-changed=build.rs");
    winresource::WindowsResource::new().set_icon("icons/icon.ico").compile().expect("application icon");
}
