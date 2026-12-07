use egui::{ColorImage, TextureHandle, TextureOptions, TextureFilter};
use std::path::Path;

pub fn load_sprite_sheet(
    ctx: &egui::Context,
    name: &str,
    path: &str,
) -> Option<TextureHandle> {
    let path = Path::new(path);
    if !path.exists() {
        log::warn!("Sprite sheet not found: {}", path.display());
        return None;
    }

    let img = image::open(path).ok()?;
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let pixels = rgba.into_raw();

    let color_image = ColorImage::from_rgba_unmultiplied(size, &pixels);

    let texture = ctx.load_texture(
        name,
        color_image,
        TextureOptions {
            magnification: TextureFilter::Nearest,
            minification: TextureFilter::Nearest,
            ..Default::default()
        },
    );

    Some(texture)
}
