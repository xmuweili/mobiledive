//! Turn a device snapshot into what the model sees: a JPEG sized so the model
//! won't resize it again (so its pixel coordinates are ours), password fields
//! blacked out, and a numbered element table in the same pixel space.

use std::fmt::Write as _;
use std::io::Cursor;

use anyhow::Result;
use image::{imageops::FilterType, DynamicImage, Rgba};
use md_device::{DeviceInfo, Element, Rect, Snapshot};

use crate::provider::ImageLimits;

pub struct Observation {
    pub jpeg: Vec<u8>,
    /// Size of the image the model sees.
    pub width: u32,
    pub height: u32,
    /// Multiply image pixels by these to get device input space.
    pub sx: f64,
    pub sy: f64,
    pub elements: Vec<Element>,
    pub app: String,
}

/// The size a model resizes an image to (aspect preserved, 28-px patch grid).
/// Port of the reference algorithm; rounding sends exact halves to even.
pub fn resized_size(width: u32, height: u32, limits: ImageLimits) -> (u32, u32) {
    let fits = |w: u32, h: u32| {
        let cw = w.div_ceil(28);
        let ch = h.div_ceil(28);
        cw * 28 <= limits.max_edge && ch * 28 <= limits.max_edge && cw * ch <= limits.max_tokens
    };
    if fits(width, height) {
        return (width, height);
    }
    if height > width {
        let (h, w) = resized_size(height, width, limits);
        return (w, h);
    }
    let aspect = width as f64 / height as f64;
    let h_for = |w: u32| ((w as f64 / aspect).round_ties_even() as u32).max(1);
    let (mut lo, mut hi) = (1u32, width);
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if fits(mid, h_for(mid)) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo, h_for(lo))
}

impl Observation {
    pub fn new(snap: Snapshot, info: &DeviceInfo, limits: ImageLimits) -> Result<Self> {
        let Snapshot { screenshot, elements, app } = snap;
        let (iw, ih) = (screenshot.width(), screenshot.height());
        // Device input space -> raw screenshot pixels.
        let (kx, ky) = (iw as f64 / info.width, ih as f64 / info.height);
        let mut img = screenshot.to_rgba8();
        for e in elements.iter().filter(|e| e.password) {
            black_out(&mut img, e.rect, kx, ky);
        }
        let (w, h) = resized_size(iw, ih, limits);
        let img = DynamicImage::ImageRgba8(img);
        let img = if (w, h) == (iw, ih) { img } else { img.resize_exact(w, h, FilterType::Triangle) };
        let mut jpeg = Vec::new();
        DynamicImage::ImageRgb8(img.to_rgb8())
            .write_with_encoder(image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut jpeg), 75))?;
        Ok(Observation {
            jpeg,
            width: w,
            height: h,
            sx: info.width / w as f64,
            sy: info.height / h as f64,
            elements,
            app,
        })
    }

    /// Image pixels -> device input space.
    pub fn to_device(&self, x: f64, y: f64) -> (f64, f64) {
        let x = x.clamp(0.0, self.width as f64 - 1.0);
        let y = y.clamp(0.0, self.height as f64 - 1.0);
        (x * self.sx, y * self.sy)
    }

    /// Device rect -> image pixels.
    pub fn to_image(&self, r: Rect) -> Rect {
        Rect { x: r.x / self.sx, y: r.y / self.sy, w: r.w / self.sx, h: r.h / self.sy }
    }

    /// 1-based element lookup.
    pub fn element(&self, n: usize) -> Option<&Element> {
        n.checked_sub(1).and_then(|i| self.elements.get(i))
    }

    /// Smallest element containing an image-pixel point.
    pub fn element_at(&self, x: f64, y: f64) -> Option<&Element> {
        let (dx, dy) = self.to_device(x, y);
        self.elements
            .iter()
            .filter(|e| dx >= e.rect.x && dx <= e.rect.x + e.rect.w && dy >= e.rect.y && dy <= e.rect.y + e.rect.h)
            .min_by(|a, b| a.rect.area().total_cmp(&b.rect.area()))
    }

    pub fn element_table(&self) -> String {
        let mut out = String::new();
        for (i, e) in self.elements.iter().enumerate() {
            let r = self.to_image(e.rect);
            let (cx, cy) = r.center();
            let _ = write!(out, "#{} {}", i + 1, e.role);
            if !e.label.is_empty() {
                let _ = write!(out, " {:?}", truncate(&e.label, 80));
            }
            if let Some(v) = &e.value {
                let _ = write!(out, " = {:?}", truncate(v, 60));
            }
            if let Some(id) = &e.ident {
                let _ = write!(out, " id={}", truncate(id, 40));
            }
            let mut flags = Vec::new();
            if e.focused {
                flags.push("focused");
            }
            if !e.enabled {
                flags.push("disabled");
            }
            if e.password {
                flags.push("password");
            }
            if e.editable {
                flags.push("editable");
            }
            if e.scrollable {
                flags.push("scrollable");
            }
            if !flags.is_empty() {
                let _ = write!(out, " [{}]", flags.join(","));
            }
            let _ = writeln!(out, " at {:.0},{:.0} size {:.0}x{:.0}", cx, cy, r.w, r.h);
        }
        out
    }
}

fn truncate(s: &str, n: usize) -> String {
    let one_line = s.replace(['\n', '\r'], " ");
    if one_line.chars().count() <= n {
        one_line
    } else {
        format!("{}…", one_line.chars().take(n).collect::<String>())
    }
}

fn black_out(img: &mut image::RgbaImage, r: Rect, kx: f64, ky: f64) {
    let (w, h) = (img.width() as f64, img.height() as f64);
    let x0 = (r.x * kx).clamp(0.0, w) as u32;
    let y0 = (r.y * ky).clamp(0.0, h) as u32;
    let x1 = ((r.x + r.w) * kx).clamp(0.0, w) as u32;
    let y1 = ((r.y + r.h) * ky).clamp(0.0, h) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{HIGH_RES_LIMITS, STANDARD_LIMITS};
    use md_device::Platform;

    #[test]
    fn resize_matches_reference_examples() {
        assert_eq!(resized_size(1920, 1080, STANDARD_LIMITS), (1456, 819));
        assert_eq!(resized_size(1075, 1520, STANDARD_LIMITS), (924, 1307));
        assert_eq!(resized_size(800, 600, STANDARD_LIMITS), (800, 600));
        let (w, h) = resized_size(1206, 2622, HIGH_RES_LIMITS);
        assert!(w.div_ceil(28) * h.div_ceil(28) <= 4784 && h <= 2576);
    }

    #[test]
    fn maps_coordinates_and_masks_passwords() {
        let info = DeviceInfo { platform: Platform::Ios, id: "x".into(), name: "x".into(), width: 400.0, height: 800.0 };
        // Screenshot at 3x scale, white.
        let shot = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(1200, 2400, Rgba([255, 255, 255, 255])));
        let pw = Element {
            role: "SecureTextField".into(),
            password: true,
            enabled: true,
            rect: Rect { x: 0.0, y: 0.0, w: 400.0, h: 100.0 },
            ..Default::default()
        };
        let snap = Snapshot { screenshot: shot, elements: vec![pw], app: "a".into() };
        let obs = Observation::new(snap, &info, STANDARD_LIMITS).unwrap();
        assert!(obs.width < 1200);
        let (dx, dy) = obs.to_device(obs.width as f64 / 2.0, obs.height as f64 / 2.0);
        assert!((dx - 200.0).abs() < 1.0 && (dy - 400.0).abs() < 1.0);
        let decoded = image::load_from_memory(&obs.jpeg).unwrap().to_rgb8();
        assert!(decoded.get_pixel(5, 5)[0] < 30, "password area must be black");
        assert!(decoded.get_pixel(5, obs.height - 5)[0] > 220);
        assert!(obs.element_table().contains("[password"));
    }
}
