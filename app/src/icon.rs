//! The Hearsmith icon, drawn in code: a rounded blue square with a
//! geometric "H". The "something to fix" variant adds an orange dot.
//!
//! Drawing it at runtime keeps it crisp at every DPI and avoids shipping
//! bitmaps. `examples/gen_icons.rs` uses the same code to produce
//! `assets/hearsmith.ico` for the installer and shortcuts.

const BLUE: [f32; 3] = [0x25 as f32, 0x63 as f32, 0xEB as f32];
const WHITE: [f32; 3] = [255.0, 255.0, 255.0];
const ORANGE: [f32; 3] = [0xF9 as f32, 0x73 as f32, 0x16 as f32];

/// Colour of the icon at a point of the unit square, or `None` if transparent.
fn shade(x: f32, y: f32, badge: bool) -> Option<[f32; 3]> {
    if badge {
        let (cx, cy, r) = (0.76, 0.76, 0.24);
        let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
        if d <= r - 0.06 {
            return Some(ORANGE);
        }
        if d <= r {
            return Some(WHITE);
        }
    }
    // Rounded square.
    let (m, radius) = (0.04, 0.22);
    let qx = (x - 0.5).abs() - (0.5 - m - radius);
    let qy = (y - 0.5).abs() - (0.5 - m - radius);
    let outside = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius;
    if outside > 0.0 {
        return None;
    }
    // "H": two posts and a bar.
    let in_rect = |x0: f32, y0: f32, x1: f32, y1: f32| x >= x0 && x <= x1 && y >= y0 && y <= y1;
    let h = in_rect(0.27, 0.24, 0.40, 0.76) || in_rect(0.60, 0.24, 0.73, 0.76) || in_rect(0.27, 0.445, 0.73, 0.555);
    Some(if h { WHITE } else { BLUE })
}

/// Renders the icon as straight-alpha RGBA, row by row from the top.
pub fn render_rgba(size: u32, badge: bool) -> Vec<u8> {
    const SS: u32 = 4; // 4×4 supersampling
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut acc = [0f32; 3];
            let mut cover = 0u32;
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) / size as f32;
                    if let Some(c) = shade(x, y, badge) {
                        for i in 0..3 {
                            acc[i] += c[i];
                        }
                        cover += 1;
                    }
                }
            }
            if cover == 0 {
                out.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                let n = cover as f32;
                out.extend_from_slice(&[
                    (acc[0] / n).round() as u8,
                    (acc[1] / n).round() as u8,
                    (acc[2] / n).round() as u8,
                    ((cover * 255) / (SS * SS)) as u8,
                ]);
            }
        }
    }
    out
}

/// Builds a `.ico` file (32-bit BMP entries) with the given sizes.
#[cfg_attr(not(test), allow(dead_code))]
pub fn ico_file(sizes: &[u32], badge: bool) -> Vec<u8> {
    let mut images = Vec::new();
    for &size in sizes {
        let rgba = render_rgba(size, badge);
        let mut img = Vec::new();
        // BITMAPINFOHEADER, height doubled (XOR + AND masks).
        img.extend_from_slice(&40u32.to_le_bytes());
        img.extend_from_slice(&(size as i32).to_le_bytes());
        img.extend_from_slice(&((size * 2) as i32).to_le_bytes());
        img.extend_from_slice(&1u16.to_le_bytes());
        img.extend_from_slice(&32u16.to_le_bytes());
        img.extend_from_slice(&[0u8; 24]);
        // Pixels bottom-up, BGRA.
        for row in (0..size).rev() {
            for col in 0..size {
                let i = ((row * size + col) * 4) as usize;
                img.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
            }
        }
        // AND mask: all zero (alpha is used), rows padded to 32 bits.
        let mask_row = size.div_ceil(32) * 4;
        img.extend(std::iter::repeat_n(0u8, (mask_row * size) as usize));
        images.push((size, img));
    }

    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, img) in &images {
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(img.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for (_, img) in images {
        out.extend_from_slice(&img);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(buf: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * size + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    fn corners_are_transparent_and_centre_is_white() {
        let img = render_rgba(32, false);
        assert_eq!(img.len(), 32 * 32 * 4);
        assert_eq!(pixel(&img, 32, 0, 0)[3], 0);
        assert_eq!(pixel(&img, 32, 16, 16), [255, 255, 255, 255]);
        assert_eq!(pixel(&img, 32, 16, 8), [0x25, 0x63, 0xEB, 255]);
    }

    #[test]
    fn badge_adds_orange() {
        let img = render_rgba(32, true);
        assert_eq!(pixel(&img, 32, 24, 24), [0xF9, 0x73, 0x16, 255]);
        assert_ne!(render_rgba(32, false), img);
    }

    #[test]
    fn ico_header() {
        let ico = ico_file(&[16, 32, 256], false);
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        assert_eq!(u16::from_le_bytes([ico[4], ico[5]]), 3);
        assert_eq!(ico[6 + 32], 0, "256 px is stored as 0");
    }
}
