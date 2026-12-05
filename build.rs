//! Build script: generates `assets/icon.ico` if absent and embeds Windows resources
//! (application icon and PE VersionInfo) into `nivora.exe`.
//! Note: `rustc` already embeds the standard `asInvoker` manifest automatically on MSVC.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let ico_path = Path::new("assets").join("icon.ico");
    if !ico_path.exists() {
        let _ = std::fs::create_dir_all("assets");
        let _ = std::fs::write(&ico_path, generate_ico());
    }

    let mut res = winresource::WindowsResource::new();
    if ico_path.exists() {
        res.set_icon(ico_path.to_str().unwrap());
    }
    res.set("CompanyName", "i7anStudio");
    res.set("ProductName", "Nivora");
    res.set(
        "FileDescription",
        "Nivora - Local Web Server Manager by i7anStudio",
    );
    res.set("OriginalFilename", "nivora.exe");
    res.set(
        "LegalCopyright",
        "Copyright (c) 2026 i7anStudio (https://github.com/i7anStudio)",
    );
    let _ = res.compile();
}

fn generate_ico() -> Vec<u8> {
    let w = 64u32;
    let h = 64u32;
    let pixel_bytes = (w * h * 4) as usize;
    let mask_row = ((w + 31) / 32 * 4) as usize;
    let mask_bytes = mask_row * h as usize;
    let dib_size = 40 + pixel_bytes + mask_bytes;

    let mut out = Vec::with_capacity(6 + 16 + dib_size);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());

    out.push(w as u8);
    out.push(h as u8);
    out.push(0);
    out.push(0);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&(dib_size as u32).to_le_bytes());
    out.extend_from_slice(&22u32.to_le_bytes());

    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&((h * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    for row in (0..h).rev() {
        for col in 0..w {
            let fx = col as f32 + 0.5;
            let fy = row as f32 + 0.5;
            let dx = (fx - 32.0).abs() - 18.0;
            let dy = (fy - 32.0).abs() - 18.0;
            let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 12.0;
            if dist > 1.0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let alpha = ((1.0 - dist.max(0.0)).clamp(0.0, 1.0) * 255.0) as u8;
            let nx = fx / 64.0;
            let ny = fy / 64.0;
            let top_tri = ny >= 0.16
                && ny <= 0.54
                && nx >= 0.58 - (ny - 0.16) * 0.85
                && nx <= 0.66 - (ny - 0.16) * 0.35;
            let mid_bar = ny >= 0.44 && ny <= 0.56 && nx >= 0.26 && nx <= 0.74;
            let bot_tri = ny >= 0.46
                && ny <= 0.84
                && nx >= 0.34 + (0.84 - ny) * 0.35 - 0.14
                && nx <= 0.42 + (0.84 - ny) * 0.85 - 0.10;
            let (r, g, b) = if top_tri || mid_bar || bot_tri {
                (56u8, 198u8, 248u8)
            } else {
                (20u8, 30u8, 56u8)
            };
            out.extend_from_slice(&[b, g, r, alpha]);
        }
    }
    out.extend(std::iter::repeat(0u8).take(mask_bytes));
    out
}
