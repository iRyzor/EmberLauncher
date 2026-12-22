//! Embedded fonts, icons and art, plus cover-cropped bitmaps so images keep
//! their rounded corners at any size.

use gpui_kit::*;
use std::{
    borrow::Cow,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

include!(concat!(env!("OUT_DIR"), "/art.rs"));

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[$(
            (concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg"))),
        )*];
    };
}

icons!(
    "arrow-left",
    "arrow-right",
    "chevron-down",
    "circle-alert",
    "circle-arrow-up",
    "circle-check",
    "clock-3",
    "corner-down-left",
    "download",
    "external-link",
    "folder-open",
    "gauge",
    "layout-grid",
    "log-out",
    "monitor-play",
    "newspaper",
    "play",
    "refresh-cw",
    "scan-line",
    "search",
    "settings",
    "shield-check",
    "sliders-horizontal",
    "square",
    "terminal",
    "trash",
    "user-round",
    "wrench",
    "x",
    "zap",
);

const FONTS: [&[u8]; 7] = [
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/Inter-Bold.ttf"),
    include_bytes!("../assets/fonts/InterDisplay-SemiBold.ttf"),
    include_bytes!("../assets/fonts/InterDisplay-Bold.ttf"),
    include_bytes!("../assets/fonts/InterDisplay-ExtraBold.ttf"),
];

const LOGO: &[u8] = include_bytes!("../assets/logo.png");

/// Our icons first, then the ones the component library draws.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ICONS.iter().find(|(p, _)| *p == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::Assets.list(path)
    }
}

pub fn load_fonts(cx: &mut App) {
    let fonts = FONTS.iter().map(|f| Cow::Borrowed(*f)).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        eprintln!("fonts unavailable: {error}");
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Source {
    /// Catalog artwork name.
    Art(String),
    Logo,
    File(PathBuf),
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    source: Source,
    width: u32,
    height: u32,
    /// Vertical anchor in percent: 0 keeps the top.
    anchor: u8,
}

/// Article pictures are shrunk to this and only this many are decoded.
const PICTURE: (u32, u32) = (1360, 2048);
const PICTURES: usize = 32;

/// Bitmaps decoded off the UI thread; `None` while pending or unreadable.
#[derive(Default)]
pub struct Bitmaps {
    ready: HashMap<Key, Option<Arc<RenderImage>>>,
    /// The pictures of the article being read.
    pictures: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    decoding: bool,
    /// Dropped bitmaps whose textures are still to be freed.
    stale: Vec<Arc<RenderImage>>,
}

fn art(name: &str) -> Option<&'static [u8]> {
    ART.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

fn read_file(path: &Path) -> Option<Vec<u8>> {
    // The engine caps downloads at 8 MiB.
    let size = std::fs::metadata(path).ok().filter(|m| m.is_file())?.len();
    (size <= 8 * 1024 * 1024).then(|| std::fs::read(path).ok())?
}

fn open(bytes: Cow<[u8]>) -> Option<image::DynamicImage> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().ok()
}

fn render(image: image::DynamicImage) -> Arc<RenderImage> {
    let mut pixels = image.into_rgba8();
    // The renderer expects BGRA.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(
        pixels
    )]))
}

/// The whole picture, no larger than the reader can show it.
fn decode_picture(path: &Path) -> Option<Arc<RenderImage>> {
    let mut full = open(read_file(path)?.into())?;
    if full.width() > PICTURE.0 || full.height() > PICTURE.1 {
        full = full.thumbnail(PICTURE.0, PICTURE.1);
    }
    Some(render(full))
}

fn decode(key: &Key) -> Option<Arc<RenderImage>> {
    let bytes: Cow<[u8]> = match &key.source {
        Source::Art(name) => art(name)?.into(),
        Source::Logo => LOGO.into(),
        Source::File(path) => read_file(path)?.into(),
    };
    let full = open(bytes)?;
    let (w, h) = (full.width(), full.height());
    if w == 0 || h == 0 {
        return None;
    }
    let ratio = key.width as f32 / key.height as f32;
    let (cw, ch) = if w as f32 / h as f32 > ratio {
        (((h as f32 * ratio) as u32).clamp(1, w), h)
    } else {
        (w, ((w as f32 / ratio) as u32).clamp(1, h))
    };
    let y = (h - ch) * key.anchor as u32 / 100;
    let mut cropped = full.crop_imm((w - cw) / 2, y, cw, ch);
    if cw > key.width {
        cropped = cropped.resize_exact(
            key.width,
            key.height,
            image::imageops::FilterType::CatmullRom,
        );
    }
    Some(render(cropped))
}

impl Bitmaps {
    /// The bitmap covering a `width` x `height` box, requesting it when missing.
    pub fn get<V: 'static>(
        &mut self,
        source: Source,
        (width, height): (f32, f32),
        anchor: u8,
        cx: &mut Context<V>,
        access: fn(&mut V) -> &mut Bitmaps,
    ) -> Option<Arc<RenderImage>> {
        // Twice the box for sharpness, in steps so resizing reuses entries.
        let step = |v: f32| ((v * 2.0 / 64.0).round().max(1.0) as u32) * 64;
        let key = Key {
            source,
            width: step(width),
            height: step(height),
            anchor,
        };
        if let Some(found) = self.ready.get(&key) {
            return found.clone();
        }
        if self.ready.len() >= 96 {
            let old = std::mem::take(&mut self.ready);
            self.stale.extend(old.into_values().flatten());
        }
        self.ready.insert(key.clone(), None);
        cx.spawn(async move |this, cx| {
            let job = key.clone();
            let bitmap = cx
                .background_executor()
                .spawn(async move { decode(&job) })
                .await;
            let _ = this.update(cx, |view, cx| {
                access(view).ready.insert(key, bitmap);
                cx.notify();
            });
        })
        .detach();
        None
    }

    /// An article picture, decoding the wanted ones one at a time.
    pub fn picture<V: 'static>(
        &mut self,
        path: &Path,
        cx: &mut Context<V>,
        access: fn(&mut V) -> &mut Bitmaps,
    ) -> Option<Arc<RenderImage>> {
        if let Some(found) = self.pictures.get(path) {
            return found.clone();
        }
        if self.decoding || self.pictures.len() >= PICTURES {
            return None;
        }
        self.decoding = true;
        let path = path.to_path_buf();
        self.pictures.insert(path.clone(), None);
        cx.spawn(async move |this, cx| {
            let job = path.clone();
            let bitmap = cx
                .background_executor()
                .spawn(async move { decode_picture(&job) })
                .await;
            let _ = this.update(cx, |view, cx| {
                let bitmaps = access(view);
                bitmaps.decoding = false;
                // Gone when the reader closed meanwhile.
                if let Some(slot) = bitmaps.pictures.get_mut(&path) {
                    *slot = bitmap;
                }
                cx.notify();
            });
        })
        .detach();
        None
    }

    pub fn release_pictures(&mut self) {
        let old = std::mem::take(&mut self.pictures);
        self.stale.extend(old.into_values().flatten());
    }

    /// Frees dropped textures; the window being drawn has to be named.
    pub fn sweep(&mut self, window: &mut Window, cx: &mut App) {
        for image in self.stale.drain(..) {
            cx.drop_image(image, Some(window));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, PICTURE, Source, decode, decode_picture};

    #[test]
    fn article_pictures_are_bounded() {
        let path = std::env::temp_dir().join(format!("ember-picture-{}.png", std::process::id()));
        image::RgbImage::new(4000, 1000).save(&path).unwrap();
        let picture = decode_picture(&path).unwrap();
        let _ = std::fs::remove_file(path);
        assert_eq!(picture.size(0).width.0, PICTURE.0 as i32);
        assert_eq!(picture.size(0).height.0, 340);
    }

    #[test]
    fn catalog_art_is_embedded_and_crops_to_the_box() {
        let game = crate::model::catalog::games()
            .iter()
            .find(|g| g.artwork.is_some())
            .unwrap();
        let image = decode(&Key {
            source: Source::Art(game.artwork.clone().unwrap()),
            width: 640,
            height: 320,
            anchor: 0,
        })
        .unwrap();
        assert_eq!(image.size(0).width.0, 640);
        assert_eq!(image.size(0).height.0, 320);
    }
}
