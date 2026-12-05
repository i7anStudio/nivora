//! Procedural Nivora application icon (64x64 RGBA) for the window & taskbar.

use eframe::egui::IconData;

pub fn app_icon() -> IconData {
    let size = 64u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let idx = ((y * size + x) * 4) as usize;

            // Rounded square background (radius 14)
            let dx = (fx - 32.0).abs() - 18.0;
            let dy = (fy - 32.0).abs() - 18.0;
            let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 12.0;
            if dist > 1.0 {
                continue;
            }
            let alpha = (1.0 - dist.max(0.0)).clamp(0.0, 1.0);

            // Deep slate-to-indigo gradient
            let t = fy / 64.0;
            let mut r = 15.0 * (1.0 - t) + 30.0 * t;
            let mut g = 23.0 * (1.0 - t) + 41.0 * t;
            let mut b = 42.0 * (1.0 - t) + 75.0 * t;

            // Lightning bolt / 'N' spark in cyan-sky (#38bdf8 -> #22d3ee)
            let in_bolt = is_in_bolt(fx / 64.0, fy / 64.0);
            if in_bolt {
                r = 56.0;
                g = 198.0;
                b = 248.0;
            }

            rgba[idx] = r as u8;
            rgba[idx + 1] = g as u8;
            rgba[idx + 2] = b as u8;
            rgba[idx + 3] = (alpha * 255.0) as u8;
        }
    }
    IconData {
        rgba,
        width: size,
        height: size,
    }
}

fn is_in_bolt(nx: f32, ny: f32) -> bool {
    // Upper-right to center-left slash + center-right to lower-left slash
    let top_tri =
        ny >= 0.16 && ny <= 0.54 && nx >= 0.58 - (ny - 0.16) * 0.85 && nx <= 0.66 - (ny - 0.16) * 0.35;
    let mid_bar = ny >= 0.44 && ny <= 0.56 && nx >= 0.26 && nx <= 0.74;
    let bot_tri = ny >= 0.46
        && ny <= 0.84
        && nx >= 0.34 + (0.84 - ny) * 0.35 - 0.14
        && nx <= 0.42 + (0.84 - ny) * 0.85 - 0.10;
    top_tri || mid_bar || bot_tri
}
