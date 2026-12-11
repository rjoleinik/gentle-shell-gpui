//! A theme's backdrop as data: what the theme file says (`background`), the
//! files it points to, and the single-file form themes are shared in.
//!
//! ```json
//! "background": {
//!   "scene": "moonlit" | "my-scene.js",   // a built-in scene, or a file beside the theme
//!   "sceneCode": "SCENES.mine = {…}",     // the scene inline (what shared files carry)
//!   "image": "art.gif" | "data:image/png;base64,…",
//!   "video": "loop.mp4" | "data:video/mp4;base64,…",
//!   "videoSpeed": 1,                      // 0.25 to 2
//!   "loop": true,                         // false holds the last frame
//!   "fit": "cover" | "contain" | "center" | "tile",
//!   "position": [0.5, 0.5],               // where the picture anchors, 0 to 1 each
//!   "parallax": 0.02,                     // how far it drifts with the pointer, 0 to 0.08
//!   "sky": ["#1a2a5e", "#0d1530"],         // a vertical gradient under everything
//!   "speed": 1, "cell": 22, "dim": 0.3, "veil": 0.5
//! }
//! ```
//!
//! A video draws instead of the image, which stays as its poster: it shows
//! until the first frame and when the video can't play. A `data:` video is
//! written once to `<app data dir>/backgrounds/` and played from there.
//! `fit` and `position` place the image and the video alike; `camera` and
//! `effects` move the image only, and only with `cover`.
//!
//! Themes made for claude-desktop-themes (`"wallpaper": "<id>"` with
//! `<id>.js` beside it, `wall-sky` in `vars`) read the same way.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine as _;
use gpui_kit::{Image, ImageFormat};
use serde_json::{Map, Value, json};

pub use gentle_core::backdrop_layout::Fit;
use gentle_core::backdrop_layout::MAX_PARALLAX;

/// The extension of a shared theme: one JSON file with its scene and image inside.
pub const SHARE_EXTENSION: &str = "gentletheme";

/// Larger scene files are refused.
const MAX_SCENE: u64 = 1 << 20;
/// Larger images are refused.
const MAX_IMAGE: u64 = 25 << 20;
/// Larger videos are refused.
pub const MAX_VIDEO: u64 = 64 << 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Backdrop {
    pub scene: Option<SceneCode>,
    pub image: Option<Arc<Image>>,
    /// The image's size in pixels, when it could be read.
    pub image_size: Option<(f32, f32)>,
    /// A slow camera over the image (`camera`); `None` holds it still.
    pub camera: Option<Camera>,
    /// Effects on the image's own pixels (`effects`), in the order drawn.
    pub effects: Vec<Effect>,
    /// Top to bottom; empty for none.
    pub sky: Vec<u32>,
    /// Seconds of scene time per second: 0 holds it still, at most 16.
    pub speed: f32,
    /// The ASCII cell size in pixels, 10 to 40.
    pub cell: f32,
    /// How much the image is darkened toward the theme's background, 0 to 0.9.
    pub dim: f32,
    /// How much the middle of the window, where the conversation is, is
    /// calmed toward the background (the sides stay lively), 0 to 1.
    pub veil: f32,
    /// A video drawn instead of the image (`video`); the image is its poster.
    pub video: Option<VideoSource>,
    /// How the image and the video fill the window.
    pub fit: Fit,
    /// Where they anchor (or what part stays when cropped), 0 to 1 each.
    pub position: (f32, f32),
    /// The share of the window they drift with the pointer, 0 (still) to
    /// [`MAX_PARALLAX`].
    pub parallax: f32,
}

impl Backdrop {
    /// A backdrop with nothing to draw yet, and the numbers a theme file
    /// that doesn't set them reads as.
    pub fn empty() -> Self {
        Self {
            scene: None,
            image: None,
            image_size: None,
            camera: None,
            effects: Vec::new(),
            sky: Vec::new(),
            speed: 1.,
            cell: 22.,
            dim: 0.,
            veil: 0.5,
            video: None,
            fit: Fit::Cover,
            position: (0.5, 0.5),
            parallax: 0.,
        }
    }

    /// Whether it animates: a scene, a video, or a picture that a camera or
    /// effects move (those run on an empty scene's clock).
    pub fn moves(&self) -> bool {
        self.scene.is_some() || self.video.is_some() || self.picture_moves()
    }

    /// Whether a camera or effects move the picture itself.
    pub fn picture_moves(&self) -> bool {
        self.image.is_some()
            && self.image_size.is_some()
            && (self.camera.is_some() || !self.effects.is_empty())
    }
}

/// A video file to play behind the panes, and how.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoSource {
    pub path: PathBuf,
    /// Playback rate, 0.25 to 2.
    pub speed: f32,
    /// Start again at the end; otherwise hold the last frame.
    pub looping: bool,
}

impl VideoSource {
    /// The slowest and fastest a video plays.
    pub const SPEEDS: (f32, f32) = (0.25, 2.);
}

/// An effect on a region of the picture itself, the way Wallpaper Engine's
/// Water Flow and Foliage Sway move a painting's own water and leaves.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    pub kind: EffectKind,
    /// The region, a polygon in image coordinates (0–1 across, 0–1 down).
    pub region: Vec<(f32, f32)>,
    /// How soft the region's edge is, as a share of the image width.
    pub feather: f32,
    /// Cycles (flow), sways (sway) or flickers (light) per second of scene
    /// time.
    pub speed: f32,
    /// How strong it is: flow's travel per cycle as a share of the image
    /// height, sway's reach as a share of the image width, light's glow.
    pub strength: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EffectKind {
    /// The region's content keeps sliding along `direction` (image axes,
    /// normalized) and loops seamlessly: falling water, a river, clouds.
    Flow { direction: (f32, f32) },
    /// The region's content ripples in place: leaves, grass, banners.
    /// `scale` is how many waves cross the region; `ratio` how much of the
    /// movement is vertical.
    Sway { scale: f32, ratio: f32 },
    /// The region's lights glow and flicker: its pixels brighter than
    /// `threshold` (0–1), and only warm ones (lamps, fire) when `warm`,
    /// brighten and bloom out `glow` (a share of the picture width), in
    /// `color` (`0xrrggbb`) or their own; `flicker` (0–1) is how far the
    /// light dips.
    Light {
        color: Option<u32>,
        threshold: f32,
        warm: bool,
        glow: f32,
        flicker: f32,
    },
}

/// At most this many effects, and points per region.
const MAX_EFFECTS: usize = 16;
const MAX_POINTS: usize = 64;

fn effect(value: &Value) -> Option<Effect> {
    let get = |key: &str| value.get(key).and_then(Value::as_f64).map(|n| n as f32);
    let pair = |value: &Value| -> Option<(f32, f32)> {
        let a = value.as_array()?;
        Some((a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32))
    };
    let region: Vec<(f32, f32)> = value
        .get("region")?
        .as_array()?
        .iter()
        .take(MAX_POINTS)
        .filter_map(pair)
        .map(|(u, v)| (u.clamp(0., 1.), v.clamp(0., 1.)))
        .collect();
    if region.len() < 3 {
        return None;
    }
    let (kind, speed, strength) = match value.get("type").and_then(Value::as_str)? {
        "flow" => {
            let (x, y) = value.get("direction").and_then(pair).unwrap_or((0., 1.));
            let length = x.hypot(y);
            if length < 1e-3 {
                return None;
            }
            (
                EffectKind::Flow {
                    direction: (x / length, y / length),
                },
                get("speed").unwrap_or(0.6).clamp(0.02, 4.),
                get("strength").unwrap_or(0.02).clamp(0.001, 0.15),
            )
        }
        "sway" => (
            EffectKind::Sway {
                scale: get("scale").unwrap_or(12.).clamp(1., 80.),
                ratio: get("ratio").unwrap_or(0.3).clamp(0., 2.),
            },
            get("speed").unwrap_or(0.35).clamp(0.02, 3.),
            get("strength").unwrap_or(0.003).clamp(0.0002, 0.03),
        ),
        "light" => (
            EffectKind::Light {
                color: value
                    .get("color")
                    .and_then(Value::as_str)
                    .and_then(|s| hex_colors(s).first().copied()),
                threshold: get("threshold").unwrap_or(0.45).clamp(0., 0.95),
                warm: value.get("key").and_then(Value::as_str) != Some("bright"),
                glow: get("glow").unwrap_or(0.01).clamp(0., 0.04),
                flicker: get("flicker").unwrap_or(0.3).clamp(0., 1.),
            },
            get("speed").unwrap_or(0.5).clamp(0.02, 6.),
            get("strength").unwrap_or(0.8).clamp(0.05, 3.),
        ),
        _ => return None,
    };
    Some(Effect {
        kind,
        region,
        feather: get("feather").unwrap_or(0.008).clamp(0., 0.06),
        speed,
        strength,
    })
}

/// A slow camera over the background image, the "Ken Burns" move that makes
/// a still picture feel filmed: it breathes in toward `focus` and drifts
/// sideways, one cycle every `period` seconds of scene time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// How much further in it goes at the deepest point, 0 to 0.3.
    pub zoom: f32,
    /// How far it drifts sideways, as a share of the window width, 0 to 0.15.
    pub pan: f32,
    /// Seconds of scene time per cycle, 10 to 900.
    pub period: f32,
    /// The point of the image it moves toward, 0 to 1 on each axis.
    pub focus: (f32, f32),
}

/// Where the image sits in a `window`-sized area at scene time `t`, as
/// `[x, y, w, h]`: covering it like `object-fit: cover`, then moved by the
/// camera. The image always covers the whole area: the camera works inside
/// the margin its zoom and pan leave.
pub fn image_rect(
    window: (f32, f32),
    image: (f32, f32),
    camera: Option<&Camera>,
    t: f64,
) -> [f32; 4] {
    let (w, h) = window;
    let cover = (w / image.0.max(1.)).max(h / image.1.max(1.));
    let Some(camera) = camera else {
        let (iw, ih) = (image.0 * cover, image.1 * cover);
        return [(w - iw) / 2., (h - ih) / 2., iw, ih];
    };
    let phase = std::f64::consts::TAU * t / f64::from(camera.period);
    // In and out on one cycle; sideways on a longer one, so the path doesn't repeat.
    let breath = (0.5 - 0.5 * phase.cos()) as f32;
    let sway = (phase / 1.7).sin() as f32;
    let scale = cover * (1. + 2. * camera.pan) * (1. + camera.zoom * breath);
    let (iw, ih) = (image.0 * scale, image.1 * scale);
    // The focus point stays where cover put it while the image grows round it.
    let (fx, fy) = camera.focus;
    let (bw, bh) = (image.0 * cover, image.1 * cover);
    let anchor = ((w - bw) / 2. + fx * bw, (h - bh) / 2. + fy * bh);
    let x = anchor.0 - fx * iw + sway * camera.pan * w;
    let y = anchor.1 - fy * ih;
    // (`max` then `min`, not `clamp`: rounding may leave `w - iw` a hair above 0.)
    [x.max(w - iw).min(0.), y.max(h - ih).min(0.), iw, ih]
}

#[derive(Debug, Clone, PartialEq)]
pub struct SceneCode {
    /// The built-in scene's name or the file's stem.
    pub name: String,
    pub code: Arc<str>,
}

/// Every `#rrggbb` in `text`, in order (a CSS gradient's stops, say).
fn hex_colors(text: &str) -> Vec<u32> {
    let bytes = text.as_bytes();
    let mut colors = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#'
            && bytes.len() >= i + 7
            && bytes[i + 1..i + 7].iter().all(u8::is_ascii_hexdigit)
            && !bytes.get(i + 7).is_some_and(u8::is_ascii_hexdigit)
        {
            colors.extend(u32::from_str_radix(&text[i + 1..i + 7], 16).ok());
            i += 7;
        } else {
            i += 1;
        }
    }
    colors
}

/// A plain file name beside the theme (no folders, nothing hidden): a
/// theme can't point at the rest of the disk.
fn beside(dir: Option<&Path>, name: &str) -> Option<std::path::PathBuf> {
    let plain = !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && !name.contains("..");
    let path = dir?.join(name);
    (plain && path.is_file()).then_some(path)
}

fn read_limited(path: &Path, limit: u64) -> Option<Vec<u8>> {
    (std::fs::metadata(path).ok()?.len() <= limit)
        .then(|| std::fs::read(path).ok())
        .flatten()
}

/// `data:<mime>;base64,<data>` as an image.
fn data_image(uri: &str) -> Option<Image> {
    let rest = uri.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let mime = meta.strip_suffix(";base64")?;
    let format = ImageFormat::from_mime_type(mime)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .ok()?;
    (bytes.len() as u64 <= MAX_IMAGE).then(|| Image::from_bytes(format, bytes))
}

fn file_image(path: &Path) -> Option<Image> {
    image_of(path.to_str()?, read_limited(path, MAX_IMAGE)?)
}

/// `bytes` as an image of the type `name`'s extension says.
fn image_of(name: &str, bytes: Vec<u8>) -> Option<Image> {
    let extension = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    let format = ImageFormat::from_mime_type(&format!(
        "image/{}",
        if extension == "jpg" {
            "jpeg"
        } else {
            &extension
        }
    ))?;
    Some(Image::from_bytes(format, bytes))
}

/// An image's size in pixels, read from its header.
fn image_size(image: &Image) -> Option<(f32, f32)> {
    imagesize::blob_size(&image.bytes)
        .ok()
        .map(|size| (size.width as f32, size.height as f32))
}

/// A picture read from disk, with its size when it could be read.
pub(super) type Picture = (Arc<Image>, Option<(f32, f32)>);

/// The picture at `path` (anywhere on disk: the person chose it) and its
/// size, when it is an image the app reads and not too big.
pub(super) fn picture_at(path: &Path) -> Option<Picture> {
    let image = file_image(path)?;
    let size = image_size(&image);
    Some((Arc::new(image), size))
}

/// The video formats a theme may carry: extension and MIME type.
const VIDEO_TYPES: [(&str, &str); 4] = [
    ("mp4", "video/mp4"),
    ("mov", "video/quicktime"),
    ("m4v", "video/x-m4v"),
    ("webm", "video/webm"),
];

/// Where videos that themes carry inline are written to be played:
/// `<app data dir>/backgrounds/` (`shared::data_dir`).
pub fn backgrounds_dir() -> Option<PathBuf> {
    crate::shared::data_dir::app().map(|dir| dir.join("backgrounds"))
}

/// A video file beside the theme, when it is one and not too big.
fn file_video(dir: Option<&Path>, name: &str) -> Option<PathBuf> {
    let path = beside(dir, name)?;
    (crate::platform::video::is_video(&path) && std::fs::metadata(&path).ok()?.len() <= MAX_VIDEO)
        .then_some(path)
}

/// `data:<video mime>;base64,<data>` written to a file in `into`, named by
/// a hash of the data so the same video is written once; its path. `None`
/// for another type, broken data or more than [`MAX_VIDEO`].
fn data_video(uri: &str, into: &Path) -> Option<PathBuf> {
    use sha2::{Digest as _, Sha256};
    let (meta, data) = uri.strip_prefix("data:")?.split_once(',')?;
    let mime = meta.strip_suffix(";base64")?;
    let (extension, _) = VIDEO_TYPES
        .iter()
        .find(|(_, m)| m.eq_ignore_ascii_case(mime))?;
    let data = data.trim();
    // Base64 is 4 characters per 3 bytes: refuse before decoding.
    if data.len() as u64 / 4 * 3 > MAX_VIDEO + 3 {
        return None;
    }
    let hash: String = Sha256::digest(data.as_bytes())[..16]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let path = into.join(format!("{hash}.{extension}"));
    if path.is_file() {
        return Some(path);
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()
        .filter(|bytes| bytes.len() as u64 <= MAX_VIDEO)?;
    std::fs::create_dir_all(into).ok()?;
    // Through a temporary file, so a half-written video is never played.
    let temp = into.join(format!("{hash}.{}.tmp", std::process::id()));
    let written = std::fs::write(&temp, bytes).and_then(|()| std::fs::rename(&temp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
        return None;
    }
    Some(path)
}

/// The video file at `path` as a `data:` URI, or why it can't be one.
fn video_uri(path: &Path) -> Result<String, String> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let (_, mime) = VIDEO_TYPES
        .iter()
        .find(|(e, _)| *e == extension)
        .ok_or_else(|| format!("{name} isn't a video themes can carry"))?;
    let bytes = read_limited(path, MAX_VIDEO)
        .ok_or_else(|| format!("the video {name} is missing or bigger than 64 MB"))?;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{data}"))
}

/// A scene by name: a `.js` file beside the theme, else a built-in one.
fn named_scene(name: &str, dir: Option<&Path>) -> Option<SceneCode> {
    let file = if name.ends_with(".js") {
        name.to_string()
    } else {
        format!("{name}.js")
    };
    if let Some(path) = beside(dir, &file) {
        let code = String::from_utf8(read_limited(&path, MAX_SCENE)?).ok()?;
        let stem = path.file_stem()?.to_string_lossy().into_owned();
        return Some(SceneCode {
            name: stem,
            code: code.into(),
        });
    }
    let name = name.trim_end_matches(".js");
    super::builtin_scene(name).map(|code| SceneCode {
        name: name.to_string(),
        code: code.into(),
    })
}

/// The backdrop of a theme file's JSON, or `None` when it has none.
/// `resolve` reads a color as the theme does (hex or a var name); `dir` is
/// the theme file's folder, where its scene, image and video files are.
pub fn parse(
    theme: &Value,
    dir: Option<&Path>,
    resolve: impl Fn(&Value) -> Option<u32>,
) -> Option<Backdrop> {
    parse_with(theme, dir, backgrounds_dir().as_deref(), resolve)
}

/// [`parse`], writing an inline video to `videos`.
fn parse_with(
    theme: &Value,
    dir: Option<&Path>,
    videos: Option<&Path>,
    resolve: impl Fn(&Value) -> Option<u32>,
) -> Option<Backdrop> {
    let empty = Value::Object(Map::new());
    let background = theme.get("background").unwrap_or(&empty);
    let field = |key: &str| background.get(key).or_else(|| theme.get(key));
    let text = |key: &str| background.get(key).and_then(Value::as_str);

    let scene = match text("sceneCode") {
        Some(code) if (code.len() as u64) <= MAX_SCENE => Some(SceneCode {
            name: "inline".to_string(),
            code: code.into(),
        }),
        _ => text("scene")
            .or_else(|| theme.get("wallpaper").and_then(Value::as_str))
            .and_then(|name| named_scene(name, dir)),
    };
    let image = text("image").and_then(|image| {
        if image.starts_with("data:") {
            data_image(image)
        } else {
            // A file beside the theme, else a shipped example's picture.
            match beside(dir, image) {
                Some(path) => file_image(&path),
                None => {
                    super::builtin_image(image).and_then(|bytes| image_of(image, bytes.to_vec()))
                }
            }
        }
    });
    let sky = match background.get("sky") {
        Some(Value::Array(colors)) => colors.iter().filter_map(&resolve).collect(),
        Some(Value::String(css)) => hex_colors(css),
        _ => theme
            .pointer("/vars/wall-sky")
            .and_then(Value::as_str)
            .map(hex_colors)
            .unwrap_or_default(),
    };
    let video = text("video").and_then(|video| {
        let path = if video.starts_with("data:") {
            data_video(video, videos?)?
        } else {
            file_video(dir, video)?
        };
        let (slowest, fastest) = VideoSource::SPEEDS;
        Some(VideoSource {
            path,
            speed: background
                .get("videoSpeed")
                .and_then(Value::as_f64)
                .map_or(1., |n| (n as f32).clamp(slowest, fastest)),
            looping: background
                .get("loop")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        })
    });
    if scene.is_none() && image.is_none() && video.is_none() && sky.is_empty() {
        return None;
    }
    let number = |key: &str| field(key).and_then(Value::as_f64).map(|n| n as f32);
    let fit = text("fit").and_then(Fit::from_id).unwrap_or_default();
    let image_size = image.as_ref().and_then(image_size);
    // The camera and effects work on a picture that covers the window.
    let movable = image_size.filter(|_| fit == Fit::Cover);
    let camera = background
        .get("camera")
        .filter(|_| movable.is_some())
        .and_then(Value::as_object)
        .map(|camera| {
            let get = |key: &str| camera.get(key).and_then(Value::as_f64).map(|n| n as f32);
            let focus = camera.get("focus").and_then(Value::as_array);
            let at = |i: usize| {
                focus
                    .and_then(|f| f.get(i))
                    .and_then(Value::as_f64)
                    .map_or(0.5, |n| (n as f32).clamp(0., 1.))
            };
            Camera {
                zoom: get("zoom").unwrap_or(0.06).clamp(0., 0.3),
                pan: get("pan").unwrap_or(0.02).clamp(0., 0.15),
                period: get("period").unwrap_or(90.).clamp(10., 900.),
                focus: (at(0), at(1)),
            }
        });
    let effects = background
        .get("effects")
        .filter(|_| movable.is_some())
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(effect).take(MAX_EFFECTS).collect())
        .unwrap_or_default();
    Some(Backdrop {
        scene,
        image: image.map(Arc::new),
        image_size,
        camera,
        effects,
        sky,
        speed: number("speed").unwrap_or(1.).clamp(0., 16.),
        cell: number("cell").unwrap_or(22.).clamp(10., 40.),
        dim: number("dim").unwrap_or(0.).clamp(0., 0.9),
        veil: number("veil").unwrap_or(0.5).clamp(0., 1.),
        video,
        fit,
        position: position(background.get("position")),
        parallax: background
            .get("parallax")
            .and_then(Value::as_f64)
            .map_or(0., |n| (n as f32).clamp(0., MAX_PARALLAX)),
    })
}

/// `[x, y]`, each 0 to 1 (the middle when missing).
pub(super) fn position(value: Option<&Value>) -> (f32, f32) {
    let at = |i: usize| {
        value
            .and_then(|v| v.get(i))
            .and_then(Value::as_f64)
            .map_or(0.5, |n| (n as f32).clamp(0., 1.))
    };
    (at(0), at(1))
}

/// The theme file `text` (in `dir`) as one self-contained file to share:
/// its scene, image and video are put inside, and a claude-desktop-themes
/// `wallpaper` becomes a `background`.
pub fn bundle(text: &str, dir: &Path) -> Result<String, String> {
    let mut theme: Value =
        serde_json::from_str(text).map_err(|e| format!("not a theme file: {e}"))?;
    let object = theme.as_object_mut().ok_or("not a theme file")?;
    let mut background = match object.remove("background") {
        Some(Value::Object(b)) => b,
        _ => Map::new(),
    };
    if let Some(Value::String(wallpaper)) = object.remove("wallpaper") {
        background
            .entry("scene")
            .or_insert(Value::String(wallpaper));
    }
    for key in ["speed", "cell"] {
        if let Some(value) = object.remove(key) {
            background.entry(key).or_insert(value);
        }
    }
    if let Some(Value::String(name)) = background.get("scene").cloned() {
        // A file beside the theme goes inside; a built-in name stays a name.
        let file = if name.ends_with(".js") {
            name.clone()
        } else {
            format!("{name}.js")
        };
        if let Some(path) = beside(Some(dir), &file) {
            let code = read_limited(&path, MAX_SCENE).ok_or("the scene file is too big")?;
            let code = String::from_utf8(code).map_err(|_| "the scene file isn't text")?;
            background.remove("scene");
            background.insert("sceneCode".into(), Value::String(code));
        } else if super::builtin_scene(name.trim_end_matches(".js")).is_none() {
            return Err(format!("the scene {name} isn't beside the theme"));
        }
    }
    if let Some(Value::String(name)) = background.get("image").cloned()
        && !name.starts_with("data:")
    {
        let image = beside(Some(dir), &name)
            .and_then(|path| file_image(&path))
            .ok_or_else(|| format!("the image {name} isn't beside the theme"))?;
        let data = base64::engine::general_purpose::STANDARD.encode(&image.bytes);
        background.insert(
            "image".into(),
            Value::String(format!("data:{};base64,{data}", image.format.mime_type())),
        );
    }
    if let Some(Value::String(name)) = background.get("video").cloned()
        && !name.starts_with("data:")
    {
        let path = beside(Some(dir), &name)
            .ok_or_else(|| format!("the video {name} isn't beside the theme"))?;
        background.insert("video".into(), Value::String(video_uri(&path)?));
    }
    if !background.is_empty() {
        object.insert("background".into(), Value::Object(background));
    }
    serde_json::to_string_pretty(&theme).map_err(|e| e.to_string())
}

/// A file name for a theme called `name`: lowercase, dashes for the rest.
pub fn file_stem(name: &str) -> String {
    let mut stem = String::new();
    for c in name.trim().chars() {
        if c.is_alphanumeric() {
            stem.extend(c.to_lowercase());
        } else if !stem.ends_with('-') && !stem.is_empty() {
            stem.push('-');
        }
    }
    let stem = stem.trim_end_matches('-').to_string();
    if stem.is_empty() {
        "theme".to_string()
    } else {
        stem
    }
}

/// The colors a scene sees as `g.theme`.
pub fn scene_colors(theme: &crate::shared::themes::Theme) -> String {
    let hex = |c: u32| format!("#{c:06x}");
    json!({
        "bg": hex(theme.bg),
        "text": hex(theme.fg),
        "muted": hex(theme.muted),
        "accent": hex(theme.accent),
        "info": hex(theme.info),
        "success": hex(theme.success),
        "warning": hex(theme.warning),
        "danger": hex(theme.danger),
        "light": theme.light,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(v: &Value) -> Option<u32> {
        v.as_str()
            .and_then(|s| s.strip_prefix('#'))
            .and_then(|h| u32::from_str_radix(h, 16).ok())
    }

    /// A fresh folder per call: tests run in parallel, and two calls in the
    /// same nanosecond must not share (and delete) one folder.
    fn temp() -> std::path::PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "gsg-backdrop-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reads_sky_from_a_list_or_a_css_gradient() {
        let theme = json!({"background": {"sky": ["#102030", "nope", "#405060"]}});
        let backdrop = parse(&theme, None, resolve).unwrap();
        assert_eq!(backdrop.sky, [0x102030, 0x405060]);

        // claude-desktop-themes keeps it as CSS in `wall-sky`.
        let theme = json!({"vars": {"wall-sky":
            "radial-gradient(120% 90% at 75% 10%, #1a2a5e, #0d1530 60%, #090f24)"}});
        let backdrop = parse(&theme, None, resolve).unwrap();
        assert_eq!(backdrop.sky, [0x1a2a5e, 0x0d1530, 0x090f24]);
        assert_eq!((backdrop.speed, backdrop.cell, backdrop.dim), (1., 22., 0.));
    }

    #[test]
    fn nothing_to_draw_is_no_backdrop_and_numbers_are_clamped() {
        assert_eq!(parse(&json!({"name": "x"}), None, resolve), None);
        let theme = json!({"background": {"scene": "moonlit", "speed": 99, "cell": 2, "dim": 5}});
        let backdrop = parse(&theme, None, resolve).unwrap();
        assert_eq!(backdrop.scene.unwrap().name, "moonlit");
        assert_eq!(
            (backdrop.speed, backdrop.cell, backdrop.dim),
            (16., 10., 0.9)
        );
    }

    #[test]
    fn scene_files_must_sit_beside_the_theme() {
        let dir = temp();
        std::fs::write(dir.join("mine.js"), "SCENES.mine = {}").unwrap();
        let theme = json!({"background": {"scene": "mine.js"}});
        let scene = parse(&theme, Some(&dir), resolve).unwrap().scene.unwrap();
        assert_eq!(
            (scene.name.as_str(), &*scene.code),
            ("mine", "SCENES.mine = {}")
        );

        // A path out of the folder is not followed.
        let theme = json!({"background": {"scene": "../mine.js", "sky": ["#000000"]}});
        assert_eq!(parse(&theme, Some(&dir), resolve).unwrap().scene, None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_shared_file_carries_its_scene_and_image_and_reads_back() {
        let dir = temp();
        std::fs::write(dir.join("koi.js"), "SCENES.koi = { draw() {} }").unwrap();
        // A 1×1 PNG.
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=")
            .unwrap();
        std::fs::write(dir.join("art.png"), &png).unwrap();
        // The claude-desktop-themes shape: `wallpaper` and `speed` at the top.
        let text = r##"{"name": "Koi", "bg": "#11332d", "wallpaper": "koi", "speed": 2,
            "background": {"image": "art.png"}}"##;
        let shared = bundle(text, &dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        let value: Value = serde_json::from_str(&shared).unwrap();
        assert_eq!(value.get("wallpaper"), None);
        let backdrop = parse(&value, None, resolve).unwrap();
        assert_eq!(&*backdrop.scene.unwrap().code, "SCENES.koi = { draw() {} }");
        assert_eq!(backdrop.image.unwrap().bytes, png);
        assert_eq!(backdrop.speed, 2.);
    }

    #[test]
    fn sharing_refuses_a_missing_scene_but_keeps_built_in_names() {
        let dir = temp();
        let missing = bundle(r#"{"name": "x", "background": {"scene": "gone.js"}}"#, &dir);
        assert!(missing.is_err());
        let built_in =
            bundle(r#"{"name": "x", "background": {"scene": "moonlit"}}"#, &dir).unwrap();
        assert!(built_in.contains(r#""scene": "moonlit""#));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_stems() {
        assert_eq!(file_stem("  Sakura Dusk!! v2 "), "sakura-dusk-v2");
        assert_eq!(file_stem("Ñandú"), "ñandú");
        assert_eq!(file_stem("///"), "theme");
    }

    #[test]
    fn reads_a_video_and_how_it_fills_the_window() {
        let dir = temp();
        std::fs::write(dir.join("loop.mp4"), b"not really a video").unwrap();
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=")
            .unwrap();
        std::fs::write(dir.join("art.png"), &png).unwrap();
        let theme = json!({"background": {
            "video": "loop.mp4", "image": "art.png", "videoSpeed": 9, "loop": false,
            "fit": "Contain", "position": [-1, 0.25], "parallax": 1,
            "camera": {}, "effects": [{"type": "flow", "region": [[0, 0], [1, 0], [1, 1]]}]
        }});
        let backdrop = parse(&theme, Some(&dir), resolve).unwrap();
        let video = backdrop.video.clone().unwrap();
        assert_eq!(video.path, dir.join("loop.mp4"));
        assert_eq!((video.speed, video.looping), (2., false), "clamped");
        assert_eq!(backdrop.fit, Fit::Contain);
        assert_eq!(backdrop.position, (0., 0.25));
        assert_eq!(backdrop.parallax, MAX_PARALLAX);
        // The image stays as the poster; camera and effects need `cover`.
        assert!(backdrop.image.is_some());
        assert_eq!((backdrop.camera, backdrop.effects.len()), (None, 0));
        let mut covering = theme.clone();
        covering["background"]["fit"] = json!("cover");
        let covering = parse(&covering, Some(&dir), resolve).unwrap();
        assert!(covering.camera.is_some() && covering.effects.len() == 1);
        assert!(backdrop.moves(), "a video moves");

        // Only a video beside the theme, of a video type.
        std::fs::write(dir.join("notes.txt"), b"x").unwrap();
        for name in ["notes.txt", "../loop.mp4", "gone.mp4"] {
            let theme = json!({"background": {"video": name}});
            assert_eq!(parse(&theme, Some(&dir), resolve), None, "{name}");
        }
        // Defaults: cover, centered, still, normal speed, looping.
        let plain = parse(
            &json!({"background": {"video": "loop.mp4"}}),
            Some(&dir),
            resolve,
        )
        .unwrap();
        assert_eq!(
            (plain.fit, plain.position, plain.parallax),
            (Fit::Cover, (0.5, 0.5), 0.)
        );
        assert_eq!(plain.video.map(|v| (v.speed, v.looping)), Some((1., true)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_inline_video_is_written_once_and_refused_when_too_big() {
        let videos = temp();
        let uri = format!(
            "data:video/webm;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(b"webm bytes")
        );
        let path = data_video(&uri, &videos).unwrap();
        assert_eq!(path.extension().unwrap(), "webm");
        assert_eq!(std::fs::read(&path).unwrap(), b"webm bytes");
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(
            data_video(&uri, &videos).unwrap(),
            path,
            "same data, same file"
        );
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            modified,
            "not written again"
        );
        assert_eq!(
            std::fs::read_dir(&videos).unwrap().count(),
            1,
            "no leftovers"
        );

        assert_eq!(data_video("data:image/png;base64,AAAA", &videos), None);
        assert_eq!(data_video("data:video/mp4;base64,%%%", &videos), None);
        let huge = format!(
            "data:video/mp4;base64,{}",
            "A".repeat((MAX_VIDEO / 3 * 4 + 8) as usize)
        );
        assert_eq!(data_video(&huge, &videos), None);
        std::fs::remove_dir_all(videos).unwrap();
    }

    #[test]
    fn a_shared_file_carries_its_video_and_plays_it_back() {
        let dir = temp();
        let bytes = b"\x00\x00\x00\x18ftypmp42 a tiny movie".to_vec();
        std::fs::write(dir.join("loop.mov"), &bytes).unwrap();
        let text = r#"{"name": "Film", "background": {"video": "loop.mov", "fit": "tile"}}"#;
        let shared = bundle(text, &dir).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();

        let value: Value = serde_json::from_str(&shared).unwrap();
        let uri = value
            .pointer("/background/video")
            .unwrap()
            .as_str()
            .unwrap();
        assert!(uri.starts_with("data:video/quicktime;base64,"), "{uri}");
        let videos = temp();
        let backdrop = parse_with(&value, None, Some(&videos), resolve).unwrap();
        let video = backdrop.video.unwrap();
        assert_eq!(video.path.parent(), Some(videos.as_path()));
        assert_eq!(video.path.extension().unwrap(), "mov");
        assert_eq!(std::fs::read(&video.path).unwrap(), bytes);
        assert_eq!(backdrop.fit, Fit::Tile);
        std::fs::remove_dir_all(videos).unwrap();

        // A video that isn't beside the theme can't be shared.
        let dir = temp();
        let missing = bundle(
            r#"{"name": "x", "background": {"video": "gone.mp4"}}"#,
            &dir,
        );
        assert!(missing.is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_camera_keeps_the_image_over_the_whole_window() {
        let camera = Camera {
            zoom: 0.3,
            pan: 0.15,
            period: 30.,
            focus: (0.9, 0.1),
        };
        // A wide image in a tall window and a tall image in a wide one, at
        // many moments: never an edge inside the window.
        for (window, image) in [
            ((800., 1000.), (3000., 1000.)),
            ((1600., 900.), (900., 1600.)),
        ] {
            for step in 0..120 {
                let [x, y, w, h] = image_rect(window, image, Some(&camera), f64::from(step) * 0.7);
                assert!(x <= 0. && y <= 0., "{x}, {y}");
                assert!(
                    x + w >= window.0 - 0.01 && y + h >= window.1 - 0.01,
                    "{x}+{w}, {y}+{h}"
                );
                assert!((w / h - image.0 / image.1).abs() < 0.001, "keeps its shape");
            }
        }
        // Without a camera it is cover: centered, filling the tighter side.
        assert_eq!(
            image_rect((800., 600.), (1600., 600.), None, 5.),
            [-400., 0., 1600., 600.]
        );
    }

    #[test]
    fn a_camera_needs_an_image_it_can_measure() {
        let dir = temp();
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=")
            .unwrap();
        std::fs::write(dir.join("art.png"), &png).unwrap();
        let theme = |background: &str| -> Value {
            serde_json::from_str(&format!(r#"{{"name": "x", "background": {background}}}"#))
                .unwrap()
        };
        let with = parse(
            &theme(r#"{"image": "art.png", "camera": {"zoom": 9, "focus": [0.2, 2]}}"#),
            Some(&dir),
            resolve,
        )
        .unwrap();
        assert_eq!(with.image_size, Some((1., 1.)));
        let camera = with.camera.unwrap();
        assert_eq!((camera.zoom, camera.focus), (0.3, (0.2, 1.)), "clamped");
        assert_eq!((camera.pan, camera.period), (0.02, 90.), "defaults");
        let without_image = parse(
            &theme(r##"{"sky": ["#000"], "camera": {}}"##),
            Some(&dir),
            resolve,
        );
        assert_eq!(without_image.unwrap().camera, None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
