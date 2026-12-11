//! A theme's scene, run in a sandboxed QuickJS on its own thread.
//!
//! The scene is JavaScript (see `kit.js` for what it can call). QuickJS here
//! has no file, network, timer or module access: a scene can only compute
//! and leave drawing commands, which this thread hands to the window as
//! [`Frame`]s. Each frame is cut off after [`FRAME_BUDGET`] and the runtime is
//! capped at [`MEMORY_LIMIT`], so a broken or hostile scene can't hang or
//! exhaust the app; after a few failures the scene stops.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rquickjs::{Context, Function, Object, Runtime, TypedArray};

const KIT: &str = include_str!("kit.js");

/// Numbers per drawing command in a frame (`op` and up to 9 arguments).
pub const STRIDE: usize = 10;
/// How long one frame of the scene may compute.
const FRAME_BUDGET: Duration = Duration::from_millis(250);
/// Memory for the whole JS runtime.
const MEMORY_LIMIT: usize = 64 << 20;
/// The most shapes a frame keeps; the rest aren't drawn. The window paints
/// every shape again on each of its redraws (streamed text, a spinner), on
/// the thread that answers the person: 60,000 shapes cost ~28 ms there per
/// redraw, this many about 5. The built-in scenes draw under 10,000.
pub const MAX_SHAPES: usize = 12_000;
/// The most path points a frame keeps; a path past them isn't drawn.
const MAX_POINTS: usize = 1 << 17;
/// The longest a frame shows. A scene that costs more than its share of the
/// CPU draws less often instead, down to this: even a frame at the
/// `FRAME_BUDGET` then takes at most an eighth of a core.
const SLOWEST: Duration = Duration::from_secs(2);
/// How long before a frame is due its turn starts: the display shows a
/// frame at its next refresh, so asking a little early lands on the refresh
/// that is due instead of the one after it. At most a sixteenth of the
/// frame: a whole 5 ms off Fluid's 16.7 ms let a 160 Hz display show 85
/// frames a second instead of 60.
const SLACK: Duration = Duration::from_millis(5);

/// [`SLACK`] for frames `interval` apart.
fn slack(interval: Duration) -> Duration {
    SLACK.min(interval / 16)
}

/// Failed frames in a row before the scene is given up.
const MAX_FAILURES: u32 = 3;

/// One computed frame: `STRIDE` numbers per command, the x, y pairs its paths
/// point into (`kit.js` documents both), where the theme's image sits in it
/// (`[x, y, w, h]`, moved by its camera) and its effects' patches, for a
/// window of `size`. `follows`: the frame before it drew the same shapes in
/// the same order, so the window can move between the two ([`tween`]).
/// `at`: when it was computed, the moment of the scene it shows.
pub struct Frame {
    pub commands: Vec<f64>,
    pub points: Vec<f64>,
    pub image: Option<[f32; 4]>,
    pub patches: Vec<super::effects::Patch>,
    pub size: (f32, f32),
    pub follows: bool,
    pub at: Instant,
}

/// Whether `commands` and `points` draw the same shapes, in the same order,
/// as `before`: the same command kinds, and paths over the same points.
fn same_shapes(before: &Frame, commands: &[f64], points: &[f64]) -> bool {
    before.commands.len() == commands.len()
        && before.points.len() == points.len()
        && before
            .commands
            .as_chunks::<STRIDE>()
            .0
            .iter()
            .zip(commands.as_chunks::<STRIDE>().0)
            .all(|(a, b)| a[0] == b[0] && (!matches!(a[0] as u32, 7 | 8) || a[1..3] == b[1..3]))
}

/// The numbers of a command (`kit.js`) that change in steps, not smoothly:
/// colors, characters, the bold flag and a path's points.
fn steps(op: u32, slot: usize) -> bool {
    match op {
        1 | 6 => slot == 6,
        2 => slot == 5,
        3 => matches!(slot, 4 | 5 | 7),
        4 => slot == 4,
        5 => matches!(slot, 6 | 7),
        7 => matches!(slot, 1 | 2 | 4),
        8 => matches!(slot, 1 | 2 | 4 | 5),
        _ => true,
    }
}

/// `to` moved `u` (0–1) of the way from `from`, which it [`Frame::follows`]:
/// what changes in steps (colors, characters, effects) is `to`'s.
pub fn tween(from: &Frame, to: &Frame, u: f32) -> Frame {
    let u = f64::from(u.clamp(0., 1.));
    let lerp = |a: f64, b: f64| a + (b - a) * u;
    let mut commands = to.commands.clone();
    for (c, a) in commands
        .as_chunks_mut::<STRIDE>()
        .0
        .iter_mut()
        .zip(from.commands.as_chunks::<STRIDE>().0)
    {
        let op = c[0] as u32;
        for slot in 1..STRIDE {
            if !steps(op, slot) {
                c[slot] = lerp(a[slot], c[slot]);
            }
        }
    }
    // A subpath's end (NaN, closed flag) stays as it is.
    let points = from
        .points
        .as_chunks::<2>()
        .0
        .iter()
        .zip(to.points.as_chunks::<2>().0)
        .flat_map(|(a, b)| {
            if b[0].is_nan() {
                *b
            } else {
                [lerp(a[0], b[0]), lerp(a[1], b[1])]
            }
        })
        .collect();
    let image = match (from.image, to.image) {
        (Some(a), Some(b)) => Some(std::array::from_fn(|i| {
            lerp(f64::from(a[i]), f64::from(b[i])) as f32
        })),
        (_, image) => image,
    };
    Frame {
        commands,
        points,
        image,
        patches: to.patches.clone(),
        size: to.size,
        follows: to.follows,
        at: to.at,
    }
}

/// What a scene reads of the shown conversation as `g.app` (`kit.js`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct AppState {
    /// The share of the context window in use, 0–1.
    pub context: Option<f64>,
    pub tokens: Option<u64>,
    pub window: Option<u64>,
    /// A compaction is running.
    pub compacting: bool,
    /// One more each time a compaction finishes.
    pub compactions: u64,
}

/// The latest frame and the one before it, and whether the window has yet
/// to show the latest.
#[derive(Default)]
struct Latest {
    frame: Option<Arc<Frame>>,
    /// The two frames before it, oldest first, for the window to move
    /// between ([`Scene::tweened`]).
    earlier: Vec<Arc<Frame>>,
    fresh: bool,
}

impl Latest {
    /// The window moves between these frames, drawing at its own rate:
    /// tweens are on and a recent frame follows the one before it.
    fn ticking(&self, tween: bool) -> bool {
        tween
            && self
                .frame
                .iter()
                .chain(&self.earlier)
                .any(|frame| frame.follows)
    }
}

/// What the window tells the scene and the scene leaves for the window.
struct Shared {
    latest: Mutex<Latest>,
    /// When the window last showed a new frame.
    shown: Mutex<Instant>,
    /// The window's size in logical pixels, as `f32` bits.
    width: AtomicU64,
    height: AtomicU64,
    /// Time moves (window focused, motion allowed, speed above 0).
    moving: AtomicBool,
    /// The shown conversation, and whether the scene has yet to see it.
    app: Mutex<AppState>,
    app_changed: AtomicBool,
    /// The scene's thread should end.
    stop: AtomicBool,
    /// Microseconds between frames, as the scene's cost and pace allow.
    interval: AtomicU64,
    /// How often the person lets scenes draw.
    pace: Mutex<Pace>,
    /// The window moves between frames that follow one another, so such
    /// frames are computed at this pace instead (`None`: it doesn't).
    tween: Mutex<Option<Pace>>,
    /// Turns of the scene's loop, so tests can see it rest.
    #[cfg(test)]
    turns: AtomicU64,
}

impl Shared {
    fn size(&self) -> (f32, f32) {
        (
            f64::from_bits(self.width.load(Ordering::Relaxed)) as f32,
            f64::from_bits(self.height.load(Ordering::Relaxed)) as f32,
        )
    }

    /// The least time between frames shown: the pace, less the slack that
    /// catches the display's refresh.
    fn gap(&self) -> Duration {
        let interval = Duration::from_micros(self.interval.load(Ordering::Relaxed));
        interval.saturating_sub(slack(interval))
    }
}

/// How often a scene may draw: at most once a `period`, its script taking
/// at most `share` of one core. A heavier scene draws less often instead
/// of costing more.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pace {
    pub period: Duration,
    pub share: f64,
}

/// How long a frame shows when the scene's frames take `cost` each, at
/// `limit`'s pace.
pub(super) fn pace(cost: Duration, limit: Pace) -> Duration {
    cost.div_f64(limit.share)
        .clamp(limit.period, SLOWEST.max(limit.period))
}

/// A running scene. Dropping it ends its thread.
pub struct Scene {
    shared: Arc<Shared>,
    /// The scene's thread, which rests until something it reads changes.
    thread: Option<std::thread::Thread>,
    /// A new frame is ready; closed once the thread ends.
    ready: async_channel::Receiver<()>,
}

/// What a scene needs besides its code.
pub struct Setup {
    /// The theme's name, for reporting a failure.
    pub theme: String,
    pub code: Arc<str>,
    /// The ASCII cell size in pixels.
    pub cell: f32,
    /// Seconds of scene time per real second.
    pub speed: f32,
    /// The theme's colors, as a JSON object (`g.theme` in the scene).
    pub colors: String,
    /// The theme's image size and camera, so each frame places the image
    /// and the scene can draw on it (`g.image`, `g.fromImage`).
    pub image: Option<((f32, f32), Option<super::model::Camera>)>,
    /// The image's bytes and its effects, decoded and prepared on the
    /// scene's thread.
    pub effects: Option<(Arc<gpui_kit::Image>, Vec<super::model::Effect>)>,
    /// The Blur slider (0–1): the effects work on the picture blurred as
    /// the window shows it.
    pub blur: f32,
}

impl Scene {
    pub fn start(setup: Setup, limit: Pace) -> Self {
        let shared = Arc::new(Shared {
            latest: Mutex::default(),
            shown: Mutex::new(Instant::now()),
            width: AtomicU64::default(),
            height: AtomicU64::default(),
            moving: AtomicBool::default(),
            app: Mutex::default(),
            app_changed: AtomicBool::default(),
            stop: AtomicBool::default(),
            interval: AtomicU64::default(),
            pace: Mutex::new(limit),
            tween: Mutex::new(None),
            #[cfg(test)]
            turns: AtomicU64::default(),
        });
        let worker = shared.clone();
        let theme = setup.theme.clone();
        let (tell, ready) = async_channel::bounded(1);
        let spawned = std::thread::Builder::new()
            .name("theme-scene".into())
            .spawn(move || {
                let theme = setup.theme.clone();
                if let Err(err) = run(&worker, setup, &tell) {
                    super::report(&theme, Some(err));
                }
            });
        let thread = match spawned {
            Ok(handle) => Some(handle.thread().clone()),
            Err(err) => {
                super::report(&theme, Some(err.to_string()));
                None
            }
        };
        Self {
            shared,
            thread,
            ready,
        }
    }

    /// Wakes the scene's thread to look at what changed. A wake that comes
    /// before it rests isn't lost: its next rest returns at once.
    fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.unpark();
        }
    }

    /// The latest frame, if any. The first call after a new frame, once the
    /// pace allows, counts as showing it: a moving scene starts its next
    /// frame then. A window that redraws sooner for its own reasons shows
    /// the frame early but doesn't hurry the next one, so the scene never
    /// draws faster than its pace.
    pub fn frame(&self) -> Option<Arc<Frame>> {
        let mut latest = self.shared.latest.lock().unwrap();
        if latest.fresh {
            let mut shown = self.shared.shown.lock().unwrap();
            if shown.elapsed() >= self.shared.gap() {
                latest.fresh = false;
                *shown = Instant::now();
                if self.shared.moving.load(Ordering::Relaxed) {
                    self.wake();
                }
            }
        }
        latest.frame.clone()
    }

    /// What the window shows while it moves between frames
    /// ([`Latest::ticking`]), or `None` when it shows each frame as it comes.
    /// It shows the scene a frame and a half behind, by the times the frames
    /// were computed: between two frames that follow one another, the pair
    /// and how far along (0–1); otherwise the frame due. So motion keeps an
    /// even speed whenever frames arrive.
    pub fn tweened(&self) -> Option<Shown> {
        let latest = self.shared.latest.lock().unwrap();
        if !latest.ticking(self.shared.tween.lock().unwrap().is_some()) {
            return None;
        }
        let interval = Duration::from_micros(self.shared.interval.load(Ordering::Relaxed));
        let shown = Instant::now().checked_sub(interval * 3 / 2)?;
        let frames: Vec<&Arc<Frame>> = latest.earlier.iter().chain(&latest.frame).collect();
        shown_at(&frames, shown)
    }
}

/// A frame to show, and the next one with how far along (0–1) toward it.
pub type Shown = (Arc<Frame>, Option<(Arc<Frame>, f32)>);

/// What `frames` (oldest first) show at `shown`: the frame due, and the next
/// one and how far along (0–1) when it follows the frame due.
fn shown_at(frames: &[&Arc<Frame>], shown: Instant) -> Option<Shown> {
    let first = *frames.first()?;
    if shown <= first.at {
        return Some((first.clone(), None));
    }
    for pair in frames.windows(2) {
        let (from, to) = (pair[0], pair[1]);
        if shown <= to.at {
            if !to.follows {
                return Some((from.clone(), None));
            }
            let span = to.at.duration_since(from.at).as_secs_f32();
            let along = shown.duration_since(from.at).as_secs_f32() / span.max(1e-3);
            return Some((from.clone(), Some((to.clone(), along.min(1.)))));
        }
    }
    Some(((*frames.last()?).clone(), None))
}

impl Scene {
    /// The pace of frames that follow one another while the window moves
    /// between them (`None`: it doesn't, and they keep the motion's pace).
    pub fn set_tween(&self, tween: Option<Pace>) {
        *self.shared.tween.lock().unwrap() = tween;
    }

    pub fn set_size(&self, width: f32, height: f32) {
        let size = (f64::from(width).to_bits(), f64::from(height).to_bits());
        let was = (
            self.shared.width.swap(size.0, Ordering::Relaxed),
            self.shared.height.swap(size.1, Ordering::Relaxed),
        );
        if was != size {
            self.wake();
        }
    }

    pub fn set_moving(&self, moving: bool) {
        if self.shared.moving.swap(moving, Ordering::Relaxed) != moving {
            self.wake();
        }
    }

    /// What the scene reads of the shown conversation; a change draws a
    /// still scene again.
    pub fn set_app(&self, app: AppState) {
        let mut seen = self.shared.app.lock().unwrap();
        if *seen != app {
            *seen = app;
            self.shared.app_changed.store(true, Ordering::Relaxed);
            self.wake();
        }
    }

    /// Draw no more often than `limit` allows.
    pub fn set_pace(&self, limit: Pace) {
        *self.shared.pace.lock().unwrap() = limit;
    }

    /// What tells the window when to show the scene's next frame.
    pub fn ready(&self) -> Ready {
        Ready {
            shared: self.shared.clone(),
            ready: self.ready.clone(),
        }
    }
}

/// Tells the window when to show a scene's next frame.
pub struct Ready {
    shared: Arc<Shared>,
    ready: async_channel::Receiver<()>,
}

impl Ready {
    /// Waits for a new frame, then says how much longer to hold it so
    /// frames show at the scene's pace; `None` once the scene has ended.
    pub async fn next(&self) -> Option<Duration> {
        self.ready.recv().await.ok()?;
        let since = self.shared.shown.lock().unwrap().elapsed();
        Some(self.shared.gap().saturating_sub(since))
    }
}

impl Drop for Scene {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.wake();
    }
}

fn js_error(ctx: &rquickjs::Ctx<'_>, err: rquickjs::Error) -> String {
    if let rquickjs::Error::Exception = err {
        let caught = ctx.catch();
        if let Some(exception) = caught.as_exception() {
            return exception.to_string();
        }
        if let Some(text) = caught.as_string().and_then(|s| s.to_string().ok()) {
            return text;
        }
        return "the scene threw".to_string();
    }
    err.to_string()
}

/// A scene loaded in its own QuickJS runtime, ready to draw frames.
pub struct Engine {
    // `context` before `runtime`: a context must go before its runtime.
    context: Context,
    _runtime: Runtime,
    epoch: Instant,
    /// Milliseconds since `epoch` after which running JS is cut off.
    deadline: Arc<AtomicU64>,
    cell: f32,
}

impl Engine {
    pub fn new(code: &str, colors: &str, cell: f32) -> Result<Self, String> {
        let runtime = Runtime::new().map_err(|e| e.to_string())?;
        runtime.set_memory_limit(MEMORY_LIMIT);
        runtime.set_max_stack_size(1 << 20);
        let epoch = Instant::now();
        let deadline = Arc::new(AtomicU64::new(u64::MAX));
        let limit = deadline.clone();
        runtime.set_interrupt_handler(Some(Box::new(move || {
            epoch.elapsed().as_millis() as u64 > limit.load(Ordering::Relaxed)
        })));
        let context = Context::full(&runtime).map_err(|e| e.to_string())?;
        let engine = Self {
            context,
            _runtime: runtime,
            epoch,
            deadline,
            cell,
        };
        engine.arm(Duration::from_secs(2));
        engine.context.with(|ctx| -> Result<(), String> {
            ctx.eval::<(), _>(format!(
                "const __MAX_SHAPES = {MAX_SHAPES}, __MAX_POINTS = {MAX_POINTS};"
            ))
            .map_err(|e| js_error(&ctx, e))?;
            ctx.eval::<(), _>(KIT).map_err(|e| js_error(&ctx, e))?;
            // A block, so the scene's own names don't clash with the kit's;
            // opened on the first line so errors name the file's own lines.
            ctx.eval::<(), _>(format!("{{{code}\n}}"))
                .map_err(|e| js_error(&ctx, e))?;
            let api: Object = ctx.globals().get("__api").map_err(|e| e.to_string())?;
            let pick: Function = api.get("pick").map_err(|e| e.to_string())?;
            if !pick.call::<_, bool>(()).map_err(|e| js_error(&ctx, e))? {
                return Err("the scene adds nothing to SCENES".to_string());
            }
            let set_theme: Function = api.get("setTheme").map_err(|e| e.to_string())?;
            let colors = ctx
                .json_parse(colors.to_string())
                .map_err(|e| js_error(&ctx, e))?;
            set_theme
                .call::<_, ()>((colors,))
                .map_err(|e| js_error(&ctx, e))
        })?;
        Ok(engine)
    }

    fn arm(&self, budget: Duration) {
        self.deadline.store(
            (self.epoch.elapsed() + budget).as_millis() as u64,
            Ordering::Relaxed,
        );
    }

    /// Hands the scene what it reads of the conversation (`g.app`).
    pub fn set_app(&self, app: AppState) -> Result<(), String> {
        self.arm(FRAME_BUDGET);
        self.context.with(|ctx| {
            let api: Object = ctx.globals().get("__api").map_err(|e| e.to_string())?;
            let set_app: Function = api.get("setApp").map_err(|e| e.to_string())?;
            set_app
                .call::<_, ()>((
                    app.context,
                    app.tokens.map(|t| t as f64),
                    app.window.map(|w| w as f64),
                    app.compacting,
                    app.compactions as f64,
                ))
                .map_err(|e| js_error(&ctx, e))
        })
    }

    /// The commands and path points for a `size` window at scene time `time`,
    /// with the theme's image at `image` (`[x, y, w, h]`), if it has one.
    pub fn frame(
        &self,
        size: (f32, f32),
        time: f64,
        image: Option<[f32; 4]>,
    ) -> Result<(Vec<f64>, Vec<f64>), String> {
        self.arm(FRAME_BUDGET);
        self.context.with(|ctx| {
            let api: Object = ctx.globals().get("__api").map_err(|e| e.to_string())?;
            let frame: Function = api.get("frame").map_err(|e| e.to_string())?;
            let image = image.map(|rect| rect.to_vec());
            let count = frame
                .call::<_, f64>((size.0, size.1, time, self.cell, image))
                .map_err(|e| js_error(&ctx, e))? as usize;
            let read = |name: &str, len: usize| -> Result<Vec<f64>, String> {
                let get: Function = api.get(name).map_err(|e| e.to_string())?;
                let buffer: TypedArray<f64> = get.call(()).map_err(|e| js_error(&ctx, e))?;
                let bytes = buffer.arraybuffer().map_err(|e| e.to_string())?;
                // SAFETY: no JS runs while `bytes` is borrowed, so nothing can
                // detach or resize the buffer under it; it's copied right away.
                let bytes = unsafe { bytes.as_bytes() }.ok_or("the frame buffer is gone")?;
                let used = (len * 8).min(bytes.len());
                Ok(bytes[..used]
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|b| f64::from_ne_bytes(*b))
                    .collect())
            };
            let pairs: Function = api.get("pointCount").map_err(|e| e.to_string())?;
            let pairs = pairs.call::<_, f64>(()).map_err(|e| js_error(&ctx, e))? as usize;
            Ok((read("out", count * STRIDE)?, read("points", pairs * 2)?))
        })
    }
}

fn run(shared: &Shared, setup: Setup, ready: &async_channel::Sender<()>) -> Result<(), String> {
    let engine = Engine::new(&setup.code, &setup.colors, setup.cell)?;
    let mut effects = setup.effects.as_ref().and_then(|(image, effects)| {
        let picture = super::effects::Picture::decode(&image.bytes, setup.blur)?;
        Some(super::effects::Effects::new(picture, effects))
    });
    let mut time = 0f64;
    let mut last = Instant::now();
    let mut failures = 0;
    let mut drawn: Option<(f32, f32)> = None;
    // A running average of what a frame costs.
    let mut cost = Duration::ZERO;
    while !shared.stop.load(Ordering::Relaxed) {
        #[cfg(test)]
        shared.turns.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        let size = shared.size();
        let moving = shared.moving.load(Ordering::Relaxed);
        let elapsed = last.elapsed().min(Duration::from_millis(250));
        last = Instant::now();
        let app_changed = shared.app_changed.swap(false, Ordering::Relaxed);
        if app_changed {
            engine.set_app(*shared.app.lock().unwrap())?;
        }
        // Held still: draw once per size, then rest until the window changes
        // the size, the motion or the conversation, or stops the scene (each
        // wakes this thread; the check runs again after any wake).
        if size.0 < 1. || size.1 < 1. || (!moving && !app_changed && drawn == Some(size)) {
            std::thread::park();
            // Scene time doesn't run while it rests.
            last = Instant::now();
            continue;
        }
        if moving {
            time += elapsed.as_secs_f64() * f64::from(setup.speed);
        } else if drawn.is_none() {
            // A still scene shows a moment into it, not its empty start.
            time = 20.;
        }
        let image = setup.image.map(|(natural, camera)| {
            super::model::image_rect(size, natural, camera.as_ref(), time)
        });
        match engine.frame(size, time, image) {
            Ok((commands, points)) => {
                failures = 0;
                if drawn.is_none() {
                    super::report(&setup.theme, None);
                }
                drawn = Some(size);
                // Effects render no finer than the window shows the picture.
                let shown = match (image, setup.image) {
                    (Some(rect), Some(((natural, _), _))) => rect[2] / natural,
                    _ => 1.,
                };
                let patches = effects
                    .as_mut()
                    .map(|e| e.render(time, shown))
                    .unwrap_or_default();
                let mut latest = shared.latest.lock().unwrap();
                let tween = shared.tween.lock().unwrap().is_some();
                let ticking_before = latest.ticking(tween);
                let previous = latest.frame.take();
                let follows = previous
                    .as_ref()
                    .is_some_and(|p| p.size == size && same_shapes(p, &commands, &points));
                latest.earlier.extend(previous);
                let keep = latest.earlier.len().saturating_sub(2);
                latest.earlier.drain(..keep);
                latest.frame = Some(Arc::new(Frame {
                    commands,
                    points,
                    image,
                    patches,
                    size,
                    follows,
                    at: started,
                }));
                latest.fresh = true;
                // A window moving between frames already draws at its own
                // rate and picks this one up: telling it would add a draw.
                let quiet = ticking_before && latest.ticking(tween);
                drop(latest);
                if !quiet {
                    // Full: the window has yet to fetch the one it was told of.
                    let _ = ready.try_send(());
                }
            }
            Err(err) => {
                failures += 1;
                if failures >= MAX_FAILURES {
                    return Err(err);
                }
            }
        }
        let spent = started.elapsed();
        cost = if cost.is_zero() {
            spent
        } else {
            (cost * 7 + spent) / 8
        };
        // While the window moves between frames, they keep the tween's
        // slower, steady pace.
        let tween = *shared.tween.lock().unwrap();
        let ticking = shared.latest.lock().unwrap().ticking(tween.is_some());
        let limit = match tween {
            Some(tween) if ticking => tween,
            _ => *shared.pace.lock().unwrap(),
        };
        let interval = pace(cost, limit);
        shared
            .interval
            .store(interval.as_micros() as u64, Ordering::Relaxed);
        // The next frame starts no sooner than the pace allows, less the
        // slack the window keeps to catch the display's refresh. A heavy
        // scene rests long, so the rest ends early for a new size, holding
        // still, the conversation or the end (each wakes this thread)...
        let due = started + interval.saturating_sub(slack(interval));
        while let Some(rest) = due.checked_duration_since(Instant::now())
            && shared.moving.load(Ordering::Relaxed)
            && !shared.stop.load(Ordering::Relaxed)
            && !shared.app_changed.load(Ordering::Relaxed)
            && shared.size() == size
        {
            std::thread::park_timeout(rest);
        }
        // ...and only once this one is on screen: a frame nobody sees is
        // wasted work, and starting right after the window shows one keeps
        // scene time in step with the display. A window moving between
        // frames shows each in turn, so they keep a steady pace instead. A
        // new size, holding still or the end stop the wait (each wakes this
        // thread).
        while shared.moving.load(Ordering::Relaxed)
            && !shared.stop.load(Ordering::Relaxed)
            && shared.size() == size
            && {
                let latest = shared.latest.lock().unwrap();
                latest.fresh && !latest.ticking(shared.tween.lock().unwrap().is_some())
            }
        {
            std::thread::park();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLORS: &str = r##"{"bg": "#000000", "accent": "#f095c8"}"##;

    #[test]
    fn every_built_in_scene_draws_within_its_budget() {
        for name in super::super::builtin_scene_names() {
            let code = super::super::builtin_scene(name).unwrap();
            let engine = Engine::new(code, COLORS, 22.).unwrap_or_else(|e| panic!("{name}: {e}"));
            for t in [0., 7.5, 31.] {
                let started = Instant::now();
                let (commands, _) = engine
                    .frame((1440., 900.), t, None)
                    .unwrap_or_else(|e| panic!("{name} at {t}: {e}"));
                assert!(commands.len() > STRIDE * 10, "{name} drew almost nothing");
                assert_eq!(commands.len() % STRIDE, 0);
                eprintln!(
                    "{name} t={t}: {} commands in {:?}",
                    commands.len() / STRIDE,
                    started.elapsed()
                );
            }
        }
    }

    #[test]
    fn the_window_shows_the_scene_by_when_each_frame_was_computed() {
        let start = Instant::now();
        let ms = |n: u64| start + Duration::from_millis(n);
        // Frames computed 100 ms, then 180 ms apart (they don't arrive
        // evenly); the third doesn't follow the second.
        let frame = |at: Instant, follows: bool| {
            Arc::new(Frame {
                commands: Vec::new(),
                points: Vec::new(),
                image: None,
                patches: Vec::new(),
                size: (1., 1.),
                follows,
                at,
            })
        };
        let (a, b, c) = (
            frame(ms(0), true),
            frame(ms(100), true),
            frame(ms(280), false),
        );
        let frames = [&a, &b, &c];
        let along = |shown: Instant| {
            let (from, to) = shown_at(&frames, shown).unwrap();
            (
                from.at,
                to.map(|(to, along)| (to.at, (along * 100.).round())),
            )
        };
        // Before the first frame: the first, still.
        assert_eq!(along(start), (ms(0), None));
        // A quarter of the way from a to b: by the clock, not by frames.
        assert_eq!(along(ms(25)), (ms(0), Some((ms(100), 25.))));
        // c doesn't follow b: b shows until c is due, then c.
        assert_eq!(along(ms(160)), (ms(100), None));
        assert_eq!(along(ms(300)), (ms(280), None));
    }

    #[test]
    fn frames_that_follow_one_another_tween_and_others_do_not() {
        let frame = |commands: Vec<f64>, points: Vec<f64>| Frame {
            commands,
            points,
            image: Some([0., 0., 100., 50.]),
            patches: Vec::new(),
            size: (800., 600.),
            follows: true,
            at: Instant::now(),
        };
        // A rect (x 0 → 10, color 0x111111 → 0x222222, alpha .2 → .6) and a
        // path over two points and a subpath end.
        let rect = |x: f64, color: f64, alpha: f64| [1., x, 0., 4., 4., 0., color, alpha, 0., 0.];
        let path = [7., 0., 3., 1., 0xffffff as f64, 1., 0., 0., 0., 0.];
        let a = frame(
            [rect(0., 0x111111 as f64, 0.2), path].concat(),
            vec![0., 0., 10., 10., f64::NAN, 1.],
        );
        let b = frame(
            [rect(10., 0x222222 as f64, 0.6), path].concat(),
            vec![20., 0., 30., 10., f64::NAN, 1.],
        );
        assert!(same_shapes(&a, &b.commands, &b.points));
        let half = tween(&a, &b, 0.5);
        assert_eq!(half.commands[1], 5.);
        // Colors step: the frame being moved toward wins.
        assert_eq!(half.commands[6], 0x222222 as f64);
        assert!((half.commands[7] - 0.4).abs() < 1e-9);
        // A path's points and line width move; its point range doesn't.
        assert_eq!(&half.commands[10..14], &[7., 0., 3., 1.]);
        assert_eq!(&half.points[..4], &[10., 0., 20., 10.]);
        assert!(half.points[4].is_nan() && half.points[5] == 1.);
        assert_eq!(half.image, Some([0., 0., 100., 50.]));

        // Another shape count, or a path over other points: no tween.
        assert!(!same_shapes(
            &a,
            &[rect(0., 0., 1.), rect(0., 0., 1.)].concat(),
            &b.points
        ));
        let moved = [rect(10., 0., 1.), [7., 1., 2., 1., 0., 1., 0., 0., 0., 0.]].concat();
        assert!(!same_shapes(&a, &moved, &b.points));
    }

    #[test]
    fn a_heavy_scene_draws_less_often_instead_of_taking_more_cpu() {
        let calm = Pace {
            period: Duration::from_secs_f64(1. / 12.),
            share: 0.08,
        };
        // Cheap: the motion's own rate.
        assert_eq!(pace(Duration::from_millis(2), calm), calm.period);
        // Heavy: a 100 ms frame keeps to 8% of a core, not 8 fps.
        let heavy = pace(Duration::from_millis(100), calm).as_secs_f64();
        assert!((heavy - 1.25).abs() < 1e-6, "{heavy}");
        // At the frame budget, never rarer than one frame every `SLOWEST`.
        assert_eq!(pace(FRAME_BUDGET * 4, calm), SLOWEST);
    }

    #[test]
    fn a_frame_keeps_at_most_the_shape_and_point_limits() {
        let shapes = "SCENES.x = { draw(g) { for (let i = 0; i < 50000; i++) g.rect(i % 900, i % 700, 2, 2, '#fff'); } }";
        let engine = Engine::new(shapes, COLORS, 22.).unwrap();
        let (commands, _) = engine.frame((900., 700.), 1., None).unwrap();
        assert_eq!(commands.len(), MAX_SHAPES * STRIDE);

        // An ASCII grid on a huge window: cells grow, and stay under the limit.
        let grid = "const C = { bg: '#223344', fg: '#556677' }; SCENES.x = { cell: () => C };";
        let engine = Engine::new(grid, COLORS, 22.).unwrap();
        let (commands, _) = engine.frame((7680., 4320.), 1., None).unwrap();
        assert!(
            commands.len() / STRIDE < MAX_SHAPES,
            "{}",
            commands.len() / STRIDE
        );

        // A path past the point limit isn't drawn; the ones before it are.
        let points = format!(
            "SCENES.x = {{ draw(g) {{ const p = []; for (let i = 0; i < {}; i++) p.push(i % 900, i % 700); \
             g.polyline([0, 0, 10, 10], '#fff'); g.polyline(p, '#fff'); }} }}",
            MAX_POINTS
        );
        let engine = Engine::new(&points, COLORS, 22.).unwrap();
        let (commands, points) = engine.frame((900., 700.), 1., None).unwrap();
        let drawn: Vec<usize> = commands
            .as_chunks::<STRIDE>()
            .0
            .iter()
            .map(|c| super::super::subpaths(&points, c[1], c[2]).count())
            .collect();
        assert_eq!(drawn, [1, 0]);
    }

    #[test]
    fn a_runaway_scene_is_cut_off_and_a_broken_one_says_why() {
        let endless = "SCENES.x = { draw() { for (;;) {} } }";
        let engine = Engine::new(endless, COLORS, 22.).unwrap();
        let started = Instant::now();
        assert!(engine.frame((800., 600.), 0., None).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));

        let broken = Engine::new("SCENES.x = { draw( }", COLORS, 22.)
            .err()
            .unwrap();
        // With where, in the file's own lines.
        assert!(
            broken.contains("missing formal parameter") && broken.contains(":1:"),
            "{broken}"
        );
        let empty = Engine::new("const nothing = 1", COLORS, 22.);
        assert!(empty.is_err_and(|e| e.contains("SCENES")));
    }

    #[test]
    fn scenes_have_no_way_out_of_the_sandbox() {
        let probe = "SCENES.x = { draw(g) { g.text(0, 0, [typeof require, typeof fetch, \
            typeof setTimeout, typeof std, typeof os].join(','), '#fff') } }";
        let engine = Engine::new(probe, COLORS, 22.).unwrap();
        let (commands, _) = engine.frame((100., 100.), 0., None).unwrap();
        let text: String = commands
            .as_chunks::<STRIDE>()
            .0
            .iter()
            .filter_map(|c| char::from_u32(c[4] as u32))
            .collect();
        assert_eq!(
            text,
            "undefined,undefined,undefined,undefined,undefined".replace(' ', "")
        );
    }

    #[test]
    fn a_scene_reads_the_conversation_as_g_app() {
        let probe = "SCENES.x = { draw(g) { g.text(0, 0, JSON.stringify(g.app), '#fff') } }";
        let engine = Engine::new(probe, COLORS, 22.).unwrap();
        let text = |engine: &Engine| -> String {
            let (commands, _) = engine.frame((100., 100.), 0., None).unwrap();
            commands
                .as_chunks::<STRIDE>()
                .0
                .iter()
                .filter_map(|c| char::from_u32(c[4] as u32))
                .collect()
        };
        // Until the window says otherwise (and always in previews).
        assert_eq!(
            text(&engine),
            r#"{"context":null,"tokens":null,"window":null,"compacting":false,"compactions":0}"#
        );
        engine
            .set_app(AppState {
                context: Some(0.25),
                tokens: Some(50_000),
                window: Some(200_000),
                compacting: true,
                compactions: 2,
            })
            .unwrap();
        assert_eq!(
            text(&engine),
            r#"{"context":0.25,"tokens":50000,"window":200000,"compacting":true,"compactions":2}"#
        );
    }

    /// The commands of one frame of `scene`, as (op, args) rows, and its points.
    fn draw(scene: &str) -> (Vec<[f64; STRIDE]>, Vec<f64>) {
        let engine = Engine::new(scene, COLORS, 22.).unwrap();
        let (commands, points) = engine.frame((800., 600.), 1., None).unwrap();
        (commands.as_chunks::<STRIDE>().0.to_vec(), points)
    }

    #[test]
    fn a_path_built_once_draws_where_the_transform_puts_it() {
        // A unit square built at the top of the file, drawn twice: moved and
        // scaled, then turned a quarter around the same spot.
        let (commands, points) = draw(
            "const SQUARE = path().rect(0, 0, 1, 1);
             SCENES.x = { draw(g) {
               g.save(); g.translate(100, 50); g.scale(10); SQUARE.fill('#fff'); g.restore();
               g.translate(100, 50); g.rotate(Math.PI / 2); g.scale(10); SQUARE.stroke('#fff', 1, 2);
             } }",
        );
        assert_eq!(commands.len(), 2);
        let pairs = |c: &[f64; STRIDE]| {
            let (start, count) = (c[1] as usize, c[2] as usize);
            points[start * 2..(start + count) * 2]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| [p[0].round(), p[1]])
                .map(|p| [p[0], if p[0].is_nan() { p[1] } else { p[1].round() }])
                .collect::<Vec<_>>()
        };
        let fill = pairs(&commands[0]);
        assert_eq!((commands[0][0], commands[0][3]), (7., 0.), "a fill");
        assert_eq!(
            &fill[..4],
            &[[100., 50.], [110., 50.], [110., 60.], [100., 60.]]
        );
        assert!(fill[4][0].is_nan() && fill[4][1] == 1., "the square closes");
        let stroke = pairs(&commands[1]);
        assert_eq!(commands[1][3], 20., "the width scales with the shape");
        assert_eq!(&stroke[..3], &[[100., 50.], [100., 60.], [90., 60.]]);
    }

    #[test]
    fn shapes_under_a_turn_become_outlines_and_plain_ones_stay_quads() {
        let (commands, _) = draw(
            "SCENES.x = { draw(g) {
               g.rect(0, 0, 10, 10, '#fff'); g.ellipse(5, 5, 4, 2, '#fff');
               g.translate(20, 0); g.rect(0, 0, 10, 10, '#fff');
               g.rotate(0.3); g.rect(0, 0, 10, 10, '#fff'); g.ellipse(5, 5, 4, 2, '#fff');
             } }",
        );
        let ops: Vec<f64> = commands.iter().map(|c| c[0]).collect();
        assert_eq!(ops, [1., 2., 1., 7., 7.]);
        assert_eq!(
            commands[2][1], 20.,
            "a translated rect is still a quad, moved"
        );
    }

    #[test]
    fn noise_is_smooth_and_the_transform_resets_every_frame() {
        let probe = "SCENES.x = { draw(g) {
               const a = noise(1.30, 2.70, 0.5), b = noise(1.31, 2.70, 0.5);
               const far = [0, 1, 2, 3, 4, 5, 6, 7].map(i => noise(i * 3.7, 1.1));
               const spread = Math.max(...far) - Math.min(...far);
               g.rect(0, 0, Math.abs(a - b) < 0.05 ? 1 : 0, spread > 0.3 ? 1 : 0, '#fff');
               g.translate(500, 500);
             } }";
        let engine = Engine::new(probe, COLORS, 22.).unwrap();
        for _ in 0..2 {
            let (commands, _) = engine.frame((800., 600.), 0., None).unwrap();
            // Nearby inputs stay close, distant ones vary; a frame's
            // translate doesn't carry into the next (x stays 0).
            assert_eq!(&commands[..5], &[1., 0., 0., 1., 1.]);
        }
    }

    /// Waits until `done` holds; the deadline only makes a missing wake fail
    /// instead of hanging.
    fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A scene drawing one small rect, as fast as `limit` lets it; one
    /// pixel wider per finished compaction.
    fn small_scene(limit: Pace) -> Scene {
        Scene::start(
            Setup {
                theme: "scene-rest-test".into(),
                code: "SCENES.x = { draw(g) { g.rect(0, 0, 1 + g.app.compactions, 1, '#fff') } }"
                    .into(),
                cell: 22.,
                speed: 1.,
                colors: COLORS.into(),
                image: None,
                effects: None,
                blur: 0.,
            },
            limit,
        )
    }

    /// A still scene that has drawn its frame for `size` and come to rest:
    /// the drawing turn's pause is at most `SLOWEST`.
    fn rested_scene(size: (f32, f32)) -> Scene {
        let scene = small_scene(Pace {
            period: Duration::from_millis(42),
            share: 0.08,
        });
        scene.set_moving(false);
        scene.set_size(size.0, size.1);
        wait_until("the first frame is drawn", || {
            scene.frame().is_some_and(|f| f.size == size)
        });
        // At rest once its loop stops turning: after the frame it still
        // paces once and uses up the wake `set_size` left.
        let mut seen = (scene.shared.turns.load(Ordering::Relaxed), Instant::now());
        wait_until("the scene's thread rests", || {
            let turns = scene.shared.turns.load(Ordering::Relaxed);
            if turns != seen.0 {
                seen = (turns, Instant::now());
            }
            seen.1.elapsed() >= Duration::from_millis(300)
        });
        scene
    }

    #[test]
    fn a_moving_scene_draws_its_next_frame_once_the_window_shows_one() {
        let scene = small_scene(Pace {
            period: Duration::from_millis(1),
            share: 1.,
        });
        scene.set_size(300., 200.);
        scene.set_moving(true);
        let fresh = || scene.shared.latest.lock().unwrap().fresh;
        wait_until("a frame is ready", fresh);
        // Unshown, the frame holds the scene: it computes nothing more.
        std::thread::sleep(Duration::from_millis(100));
        let turns = scene.shared.turns.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(scene.shared.turns.load(Ordering::Relaxed), turns);
        // Shown, it lets the scene draw the next one (which may already be
        // fresh again by the time this thread looks).
        let shown = scene.frame().unwrap();
        wait_until("the next frame", || {
            let latest = scene.shared.latest.lock().unwrap();
            latest.fresh
                && latest
                    .frame
                    .as_ref()
                    .is_some_and(|f| !Arc::ptr_eq(f, &shown))
        });
    }

    #[test]
    fn a_still_drawn_scene_does_not_wake_its_thread() {
        let scene = rested_scene((300., 200.));
        let before = scene.shared.turns.load(Ordering::Relaxed);
        // The window tells it the same things on every render.
        for _ in 0..20 {
            scene.set_size(300., 200.);
            scene.set_moving(false);
            scene.set_app(AppState::default());
            std::thread::sleep(Duration::from_millis(100));
        }
        let turns = scene.shared.turns.load(Ordering::Relaxed) - before;
        eprintln!("a still scene turned {turns} times in 2 s");
        // One spurious wake is allowed; polling would turn about 20 times.
        assert!(turns <= 1, "a still scene turned {turns} times in 2 s");
    }

    #[test]
    fn a_still_scene_draws_again_for_a_new_size() {
        let scene = rested_scene((300., 200.));
        scene.set_size(640., 480.);
        wait_until("a frame for the new size", || {
            scene.frame().is_some_and(|f| f.size == (640., 480.))
        });
    }

    #[test]
    fn a_still_scene_draws_again_when_the_conversation_changes() {
        let scene = rested_scene((300., 200.));
        scene.set_app(AppState {
            compactions: 3,
            ..AppState::default()
        });
        wait_until("a frame that sees the change", || {
            scene.frame().is_some_and(|f| f.commands[3] == 4.)
        });
    }

    #[test]
    fn a_still_scene_draws_again_when_it_moves() {
        let scene = rested_scene((300., 200.));
        let still = scene.frame().unwrap();
        scene.set_moving(true);
        wait_until("a new frame", || {
            scene.frame().is_some_and(|f| !Arc::ptr_eq(&f, &still))
        });
    }

    #[test]
    fn dropping_a_still_scene_ends_its_thread() {
        let scene = rested_scene((300., 200.));
        let shared = Arc::downgrade(&scene.shared);
        drop(scene);
        // The thread holds the other reference until it ends.
        wait_until("the scene's thread ends", || shared.strong_count() == 0);
    }

    #[test]
    fn pixel_art_draws_one_crisp_rect_per_run_and_mirrors() {
        let (commands, _) = draw(
            "const ART = pixels(['aab.', '.a  '], { a: '#ff0000', b: '#00ff00' });
             SCENES.x = { draw(g) { g.pixels(ART, 10.4, 20.6, 3); g.pixels(ART, 0, 0, 2, 1, true); } }",
        );
        let rects: Vec<[f64; 5]> = commands
            .iter()
            .map(|c| [c[1], c[2], c[3], c[4], c[6]])
            .collect();
        let (red, green) = (f64::from(0xff0000), f64::from(0x00ff00));
        assert_eq!(
            rects,
            [
                // Snapped to (10, 21); "aa" is one rect, see-through skipped.
                [10., 21., 6., 3., red],
                [16., 21., 3., 3., green],
                [13., 24., 3., 3., red],
                // Mirrored in its 4-pixel width.
                [4., 0., 4., 2., red],
                [2., 0., 2., 2., green],
                [4., 2., 2., 2., red],
            ]
        );
    }
}
