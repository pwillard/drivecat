//! Draws the program icon: assets/DriveCatalog.png (256 px) and DriveCatalog.ico.
//! `cargo run --example make_icon`
use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::{ExtendedColorType, ImageEncoder, Rgba, RgbaImage, imageops};

/// Distance from a point to a rounded box (negative inside).
fn rbox(x: f32, y: f32, b: [f32; 4], r: f32) -> f32 {
    let cx = x.clamp(b[0] + r, b[2] - r);
    let cy = y.clamp(b[1] + r, b[3] - r);
    ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r
}

fn main() {
    let n = 256u32;
    let img = RgbaImage::from_fn(n, n, |px, py| {
        let (x, y) = ((px as f32 + 0.5) / 256.0, (py as f32 + 0.5) / 256.0);
        let edge = rbox(x, y, [0.04, 0.04, 0.96, 0.96], 0.18);
        if edge > 0.0 {
            return Rgba([0, 0, 0, 0]);
        }
        let mut c = [32u8, 52, 78];
        // two stacked drives
        for top in [0.20, 0.46] {
            if rbox(x, y, [0.15, top, 0.85, top + 0.21], 0.05) < 0.0 {
                c = [205, 216, 228];
            }
            if ((x - 0.75).powi(2) + (y - top - 0.105).powi(2)).sqrt() < 0.028 {
                c = [60, 190, 100];
            }
            if rbox(x, y, [0.22, top + 0.09, 0.48, top + 0.12], 0.014) < 0.0 {
                c = [110, 128, 148];
            }
        }
        // magnifying glass
        let d = ((x - 0.60).powi(2) + (y - 0.62).powi(2)).sqrt();
        let t = ((x - 0.60) + (y - 0.62)) / 2.0;
        let off = ((x - 0.60) - (y - 0.62)).abs() / std::f32::consts::SQRT_2;
        if d < 0.135 {
            c = [150, 210, 245];
        }
        if (0.125..0.17).contains(&d) || (off < 0.03 && (0.11..0.225).contains(&t)) {
            c = [255, 176, 50];
        }
        let a = ((-edge * 256.0 / 1.5).clamp(0.0, 1.0) * 255.0) as u8;
        Rgba([c[0], c[1], c[2], a])
    });
    std::fs::create_dir_all("assets").expect("assets folder");
    img.save("assets/DriveCatalog.png").expect("writing png");
    let frames: Vec<IcoFrame> = [16u32, 24, 32, 48, 64, 256]
        .iter()
        .map(|&s| {
            let small = imageops::resize(&img, s, s, imageops::FilterType::Lanczos3);
            let mut buf = Vec::new();
            image::codecs::png::PngEncoder::new(&mut buf)
                .write_image(small.as_raw(), s, s, ExtendedColorType::Rgba8)
                .expect("png");
            IcoFrame::with_encoded(buf, s, s, ExtendedColorType::Rgba8).expect("frame")
        })
        .collect();
    let f = std::fs::File::create("assets/DriveCatalog.ico").expect("ico");
    IcoEncoder::new(f)
        .encode_images(&frames)
        .expect("writing ico");
}
