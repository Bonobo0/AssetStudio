#![allow(dead_code)]
// Verify the preview core independently from the main window and OS display.
#[path = "../src/files.rs"]
mod files;
#[path = "../src/look.rs"]
mod look;
#[path = "../src/looks.rs"]
mod looks;
#[path = "../src/postfx.rs"]
mod postfx;

#[test]
fn preview_frame_uses_opaque_pixels_and_stable_dimensions() {
    let image = look::render_rgba(&look::LookPreset::default(), 96, 64);
    assert_eq!(image.len(), 96 * 64 * 4);
    assert!(image.chunks_exact(4).all(|p| p[3] == 255));
}
