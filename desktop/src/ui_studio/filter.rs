use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureId, TextureOptions, Vec2};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum ImageFilter {
    #[default]
    Point,
    Linear,
}

impl ImageFilter {
    fn options(self) -> TextureOptions {
        match self {
            Self::Point => TextureOptions::NEAREST,
            Self::Linear => TextureOptions::LINEAR,
        }
    }

    pub(super) fn control(
        &mut self,
        ui: &mut egui::Ui,
        textures: &mut BTreeMap<String, ImageTexture>,
    ) {
        let previous = *self;
        egui::ComboBox::from_id_salt("ui-studio-image-filter")
            .selected_text(match self {
                Self::Point => "Point",
                Self::Linear => "Linear",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(self, Self::Point, "Point");
                ui.selectable_value(self, Self::Linear, "Linear");
            })
            .response
            .on_hover_text("이미지 필터");
        if previous != *self {
            for texture in textures.values_mut() {
                texture.set_filter(*self);
            }
        }
    }
}

pub(super) struct ImageTexture {
    handle: TextureHandle,
    first_texel: Color32,
}

impl ImageTexture {
    pub(super) fn new(
        ctx: &egui::Context,
        name: &str,
        image: ColorImage,
        filter: ImageFilter,
    ) -> Self {
        let first_texel = image.pixels[0];
        Self {
            handle: ctx.load_texture(name, image, filter.options()),
            first_texel,
        }
    }

    fn set_filter(&mut self, filter: ImageFilter) {
        // egui_glow applies sampler options for partial uploads as well.
        // Resend one unchanged pixel instead of keeping a full CPU-side copy.
        self.handle.set_partial(
            [0, 0],
            ColorImage::filled([1, 1], self.first_texel),
            filter.options(),
        );
    }

    pub(super) fn id(&self) -> TextureId {
        self.handle.id()
    }

    pub(super) fn size_vec2(&self) -> Vec2 {
        self.handle.size_vec2()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_textures_default_to_point_and_switch_without_reuploading_the_image() {
        let ctx = egui::Context::default();
        let first = Color32::from_rgba_unmultiplied(11, 99, 31, 128);
        let mut texture = ImageTexture::new(
            &ctx,
            "pixel-art.png",
            ColorImage::filled([16, 8], first),
            ImageFilter::default(),
        );
        let id = texture.id();
        let upload = ctx.tex_manager().write().take_delta();
        let (_, delta) = upload.set.iter().find(|(key, _)| *key == id).unwrap();
        assert_eq!(delta.options, TextureOptions::NEAREST);
        assert_eq!(delta.image.size(), [16, 8]);
        assert!(delta.pos.is_none());

        texture.set_filter(ImageFilter::Linear);
        let update = ctx.tex_manager().write().take_delta();
        let [(updated, delta)] = update.set.as_slice() else {
            panic!("filter switch should queue one texture delta");
        };
        assert_eq!(*updated, id);
        assert_eq!(delta.options, TextureOptions::LINEAR);
        assert_eq!(delta.pos, Some([0, 0]));
        let egui::ImageData::Color(pixel) = &delta.image;
        assert_eq!(pixel.pixels, [first]);
        assert!(update.free.is_empty());
        assert_eq!(texture.size_vec2(), egui::vec2(16.0, 8.0));

        texture.set_filter(ImageFilter::Point);
        let update = ctx.tex_manager().write().take_delta();
        assert_eq!(update.set[0].1.options, TextureOptions::NEAREST);
    }
}
