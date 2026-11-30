//! Collie's logo, drawn beside its name at the start of the window's top row.
use rune::{El, Image, ImageCache, SurfaceFit, Waker, el};

// Rendered from assets/icon.svg by scripts/make-icon.sh.
const ICON: &[u8] = include_bytes!("../../assets/logo.png");
const SIZE: f32 = 26.0;

#[derive(Default)]
pub(crate) struct Logo(Option<(ImageCache, Image)>);

impl Logo {
    pub(crate) fn load(&mut self, waker: Waker) {
        let cache = ImageCache::new(waker);
        let image = cache.load(ICON);
        self.0 = Some((cache, image));
    }

    /// Nothing until the drawing has been rasterized, so the name never jumps sideways
    /// for a frame of empty space.
    pub(crate) fn view(&self) -> Option<El> {
        let (_, image) = self.0.as_ref()?;
        image.size()?;
        Some(
            el().key("app-logo")
                .size(SIZE, SIZE)
                .pixels_fit(image.pixels(), SurfaceFit::Fit),
        )
    }
}

#[test]
fn the_logo_decodes() {
    let cache = ImageCache::new(std::sync::Arc::new(|| {}));
    let image = cache.load(ICON);
    assert_eq!(image.wait().ok(), Some([104, 104]), "{:?}", image.error());
}
