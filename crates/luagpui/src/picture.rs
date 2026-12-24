//! `gpui.ui.live_picture`: a picture that the host draws itself, such as the view
//! of a 3D renderer.
//!
//! The host makes a [`LivePicture`] and gives it to Lua, for instance as a field of
//! its [module](crate::Host::module). It pushes frames from any thread. Only the
//! newest is kept, so a host that is faster than the window replaces frames that
//! nobody saw. Lua isn't called for a frame.
//!
//! Each element that shows the picture has a [`Viewer`]: gpui state of the
//! [`HostView`](crate::host_element::HostView), so it lives as long as the element. A
//! new frame wakes its task, which notifies it, and gpui then draws the element.
//! While building, it takes the newest frame and gives the one before back to gpui
//! (`drop_image`): gpui has a texture for each picture (one of its own for a large
//! one), which it can't refill, but frees when no frame shows it any more.
//!
//! The frame's bytes are copied to the GPU on the main thread. See docs/perf.md for
//! what that costs, and what gpui's `surface` would.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, Bounds, Context, Corners, IntoElement, Pixels, RenderImage, Styled, Task, Window, canvas,
    px, size,
};
use image::{Frame, RgbaImage};
use mlua::{AnyUserData, Lua, LuaString, MetaMethod, Table, UserData, UserDataMethods, Value};

use crate::element::{ObjectFit, rt_err};
use crate::host_element::{ElementOptions, constructor};

/// gpui's limit for the width and height of a picture.
const MAX_SIDE: u32 = 16384;

/// The order of the four bytes of a pixel. The colors are sRGB, and alpha is
/// straight (not premultiplied): 255 is opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    /// What gpui draws, so it costs nothing to convert.
    Bgra8,
    Rgba8,
}

/// The size at which a [`LivePicture`] is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureSize {
    /// In the pixels of the display. A frame of this size is shown pixel by pixel.
    pub width: u32,
    pub height: u32,
    /// How many of those make a pixel of Lua's `style` and events: 2 on a Retina
    /// display.
    pub scale: f32,
}

impl PictureSize {
    fn area(&self) -> u64 {
        u64::from(self.width) * u64::from(self.height)
    }
}

/// How many frames there were. See [`LivePicture::stats`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PictureStats {
    pub pushed: u64,
    /// Those that a window drew. The others came too fast, or nothing showed them.
    pub shown: u64,
}

/// Why a frame can't be shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PictureError(String);

impl fmt::Display for PictureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PictureError {}

/// A picture that the host changes as often as it likes, and that Lua shows with
/// `gpui.ui.live_picture({ picture = ... })`.
///
/// This is a handle. Clones are the same picture, and can be sent to other threads.
/// It is also a Lua value: put it in a table, or return it from a function.
///
/// ```no_run
/// # use luagpui::{Host, LivePicture, PixelFormat};
/// let picture = LivePicture::new();
/// let (resized, sizes) = std::sync::mpsc::channel();
/// picture.on_resize(move |size| {
///     let _ = resized.send(size); // to the thread that draws
/// });
/// let frames = picture.clone();
/// std::thread::spawn(move || {
///     for size in sizes {
///         let Some(size) = size else { continue }; // not visible
///         let gray = vec![128; size.width as usize * size.height as usize * 4];
///         let _ = frames.push(PixelFormat::Rgba8, size.width, size.height, gray);
///     }
/// });
/// Host::new().module("myapp", move |lua| {
///     let m = lua.create_table()?;
///     m.set("view", picture)?; // gpui.ui.live_picture({ picture = myapp.view })
///     Ok(m)
/// });
/// ```
#[derive(Clone, Default)]
pub struct LivePicture(Arc<Mutex<State>>);

type OnResize = Arc<dyn Fn(Option<PictureSize>) + Send + Sync>;

#[derive(Default)]
struct State {
    latest: Option<Latest>,
    stats: PictureStats,
    viewers: BTreeMap<u64, ViewerEntry>,
    last_viewer: u64,
    /// The last one reported.
    size: Option<PictureSize>,
    on_resize: Vec<OnResize>,
}

struct Latest {
    image: Arc<RenderImage>,
    shown: bool,
}

struct ViewerEntry {
    /// Holds one message: a second frame before the window draws changes nothing.
    wake: mpsc::Sender<()>,
    size: Option<PictureSize>,
}

impl State {
    fn wake(&mut self) {
        for viewer in self.viewers.values_mut() {
            // Full: it is going to draw anyway.
            let _ = viewer.wake.try_send(());
        }
    }
}

impl LivePicture {
    pub fn new() -> Self {
        Self::default()
    }

    /// Shows a new frame, from any thread. `pixels` has `width * height * 4` bytes,
    /// rows from the top. It may have any size: the element scales it. A frame that
    /// wasn't drawn yet is dropped.
    pub fn push(
        &self,
        format: PixelFormat,
        width: u32,
        height: u32,
        mut pixels: Vec<u8>,
    ) -> Result<(), PictureError> {
        let len = check(width, height)?;
        if pixels.len() != len {
            let got = pixels.len();
            return Err(PictureError(format!(
                "a frame of {width}x{height} pixels has {len} bytes, got {got}"
            )));
        }
        if format == PixelFormat::Rgba8 {
            for pixel in pixels.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
        }
        self.show(width, height, pixels)
    }

    /// The same for pixels that are borrowed, or whose rows are padded, like those of
    /// a mapped wgpu buffer: a row starts every `bytes_per_row` bytes.
    pub fn push_rows(
        &self,
        format: PixelFormat,
        width: u32,
        height: u32,
        bytes_per_row: usize,
        pixels: &[u8],
    ) -> Result<(), PictureError> {
        let len = check(width, height)?;
        let row = width as usize * 4;
        // The last row needs no padding.
        let needed = bytes_per_row
            .checked_mul(height as usize - 1)
            .and_then(|n| n.checked_add(row));
        if bytes_per_row < row || needed.is_none_or(|needed| pixels.len() < needed) {
            let got = pixels.len();
            return Err(PictureError(format!(
                "{got} bytes with {bytes_per_row} per row are too few for a frame of \
                 {width}x{height} pixels"
            )));
        }
        let mut packed = vec![0; len];
        let rows = pixels.chunks(bytes_per_row);
        for (to, from) in packed.chunks_exact_mut(row).zip(rows) {
            let from = &from[..row];
            match format {
                PixelFormat::Bgra8 => to.copy_from_slice(from),
                PixelFormat::Rgba8 => {
                    let to = to.as_chunks_mut::<4>().0.iter_mut();
                    for (to, [r, g, b, a]) in to.zip(from.as_chunks::<4>().0) {
                        *to = [*b, *g, *r, *a];
                    }
                }
            }
        }
        self.show(width, height, packed)
    }

    fn show(&self, width: u32, height: u32, bgra: Vec<u8>) -> Result<(), PictureError> {
        // gpui's pictures are BGRA in a type that says RGBA.
        let buffer = RgbaImage::from_raw(width, height, bgra)
            .ok_or_else(|| PictureError("too few bytes".into()))?;
        let image = Arc::new(RenderImage::new(vec![Frame::new(buffer)]));
        let replaced = {
            let mut state = self.state();
            state.stats.pushed += 1;
            state.wake();
            let shown = false;
            state.latest.replace(Latest { image, shown })
        };
        // Not while others wait for the lock: it may be large.
        drop(replaced);
        Ok(())
    }

    /// Shows nothing, until the next frame.
    pub fn clear(&self) {
        let replaced = {
            let mut state = self.state();
            state.wake();
            state.latest.take()
        };
        drop(replaced);
    }

    /// The size at which the picture is shown, which is the best one for a frame.
    /// `None`: no element shows it (or none with an area), so there is no need to
    /// draw. If several elements do, this is the size of the largest.
    pub fn size(&self) -> Option<PictureSize> {
        self.state().size
    }

    /// Calls `f` with [`size`](Self::size) now, and then on the main thread whenever
    /// it changes, also when the window moves to a display with another scale. `f`
    /// runs while the window is being drawn, so it should only pass the size on. It
    /// stays for as long as the picture.
    pub fn on_resize(&self, f: impl Fn(Option<PictureSize>) + Send + Sync + 'static) {
        let f: OnResize = Arc::new(f);
        let size = {
            let mut state = self.state();
            state.on_resize.push(f.clone());
            state.size
        };
        f(size);
    }

    /// How many frames were pushed, and how many were shown.
    pub fn stats(&self) -> PictureStats {
        self.state().stats
    }

    #[cfg(test)]
    pub(crate) fn latest(&self) -> Option<Arc<RenderImage>> {
        self.state().latest.as_ref().map(|l| l.image.clone())
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add_viewer(&self) -> (u64, mpsc::Receiver<()>) {
        let (wake, woken) = mpsc::channel(0);
        let mut state = self.state();
        state.last_viewer += 1;
        let id = state.last_viewer;
        state.viewers.insert(id, ViewerEntry { wake, size: None });
        (id, woken)
    }

    /// Notes the size of a viewer; `None` if it is gone. Reports a change.
    fn resize(&self, viewer: u64, size: Option<Option<PictureSize>>) {
        let (largest, listeners) = {
            let mut state = self.state();
            match size {
                Some(size) => {
                    if let Some(viewer) = state.viewers.get_mut(&viewer) {
                        viewer.size = size;
                    }
                }
                None => {
                    state.viewers.remove(&viewer);
                }
            }
            let sizes = state.viewers.values().filter_map(|v| v.size);
            let largest = sizes.max_by_key(PictureSize::area);
            if largest == state.size {
                return;
            }
            state.size = largest;
            (largest, state.on_resize.clone())
        };
        for f in listeners {
            f(largest);
        }
    }
}

/// The number of bytes of a frame.
fn check(width: u32, height: u32) -> Result<usize, PictureError> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(PictureError(format!(
            "a frame must have 1 to {MAX_SIDE} pixels per side, got {width}x{height}"
        )));
    }
    Ok(width as usize * height as usize * 4)
}

impl UserData for LivePicture {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("size", |_, this, ()| {
            Ok(match this.size() {
                Some(s) => (Some(s.width), Some(s.height), Some(s.scale)),
                None => (None, None, None),
            })
        });
        methods.add_meta_method(MetaMethod::ToString, |_, _, ()| Ok("LivePicture"));
    }
}

/// Installs `gpui.ui.live_picture({ picture, object_fit?, ... })`.
pub(crate) fn install(lua: &Lua, ui: &Table) -> mlua::Result<()> {
    let parse = |opts: &mut ElementOptions| {
        let picture = picture(opts.take("picture")?)?;
        let fit = match opts.take::<Option<LuaString>>("object_fit")? {
            Some(name) => ObjectFit::parse(&name.to_string_lossy())
                .map_err(|e| rt_err(format!("live_picture: {e}")))?,
            None => ObjectFit::Fill,
        };
        Ok(move |corners, window: &mut Window, cx: &mut App| {
            let viewer = window.use_keyed_state("live_picture", cx, |_, cx| Viewer::new(cx));
            let (picture, id, image) = viewer.update(cx, |viewer, cx| {
                viewer.show(&picture, window, cx);
                (picture.clone(), viewer.id, viewer.image.clone())
            });
            let element = canvas(
                move |bounds, window, _| {
                    picture.resize(id, Some(device_size(bounds, window)));
                },
                move |bounds, (), window, _| {
                    if let Some(image) = image {
                        paint(bounds, corners, image, fit, window);
                    }
                },
            );
            Ok(element.absolute().size_full().into_any_element())
        })
    };
    ui.set("live_picture", constructor(lua, "live_picture", parse)?)
}

fn picture(value: Value) -> mlua::Result<LivePicture> {
    let picture = value.as_userdata().map(AnyUserData::borrow::<LivePicture>);
    match picture {
        Some(Ok(picture)) => Ok(picture.clone()),
        _ => Err(rt_err(format!(
            "live_picture: opts.picture must be a picture of the host (a LivePicture), got {}",
            value.type_name()
        ))),
    }
}

/// What gpui covers with a picture that fills `bounds`. `None` if that is nothing.
fn device_size(bounds: Bounds<Pixels>, window: &Window) -> Option<PictureSize> {
    let scale = window.scale_factor();
    // gpui rounds each edge to the pixels of the display.
    let length = |from, to| {
        let snap = |edge| f32::from(window.pixel_snap(edge)) * scale;
        (snap(to) - snap(from)).round().max(0.) as u32
    };
    let width = length(bounds.left(), bounds.right());
    let height = length(bounds.top(), bounds.bottom());
    (width > 0 && height > 0).then_some(PictureSize {
        width,
        height,
        scale,
    })
}

fn paint(
    bounds: Bounds<Pixels>,
    corners: Corners<Pixels>,
    image: Arc<RenderImage>,
    fit: ObjectFit,
    window: &mut Window,
) {
    let target = match fit {
        ObjectFit::Fill => bounds,
        // gpui counts the picture's pixels in those of the layout.
        fit => {
            let scale = window.scale_factor();
            let pixels = image.size(0).map(|n| n.0 as f32 / scale);
            let natural = size(px(pixels.width), px(pixels.height));
            place(fit, bounds, natural)
        }
    };
    if let Err(e) = window.paint_image(bounds, target, corners, image, 0, false) {
        crate::runtime::print_err!("luagpui: can't draw a live picture: {e:#}");
    }
}

/// Where a picture of the size `natural` goes: in the middle of `bounds`.
fn place(fit: ObjectFit, bounds: Bounds<Pixels>, natural: gpui::Size<Pixels>) -> Bounds<Pixels> {
    let (x, y) = (
        bounds.size.width / natural.width,
        bounds.size.height / natural.height,
    );
    let (x, y) = match fit {
        ObjectFit::Fill => (x, y),
        ObjectFit::Contain => (x.min(y), x.min(y)),
        ObjectFit::Cover => (x.max(y), x.max(y)),
        ObjectFit::ScaleDown => (x.min(y).min(1.), x.min(y).min(1.)),
        ObjectFit::None => (1., 1.),
    };
    Bounds::centered_at(bounds.center(), size(natural.width * x, natural.height * y))
}

/// An element that shows a [`LivePicture`].
struct Viewer {
    picture: Option<LivePicture>,
    /// What `picture` knows this viewer by.
    id: u64,
    /// The frame it shows.
    image: Option<Arc<RenderImage>>,
    /// Notifies this viewer when there is a new frame.
    woken: Task<()>,
}

impl Viewer {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            this.leave();
            if let Some(image) = this.image.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            picture: None,
            id: 0,
            image: None,
            woken: Task::ready(()),
        }
    }

    fn leave(&mut self) {
        if let Some(picture) = self.picture.take() {
            picture.resize(self.id, None);
        }
    }

    /// Takes the newest frame of `picture`, which is about to be drawn.
    fn show(&mut self, picture: &LivePicture, window: &mut Window, cx: &mut Context<Self>) {
        let same = |old: &LivePicture| Arc::ptr_eq(&old.0, &picture.0);
        if !self.picture.as_ref().is_some_and(same) {
            self.leave();
            let (id, mut woken) = picture.add_viewer();
            (self.id, self.picture) = (id, Some(picture.clone()));
            self.woken = cx.spawn(async move |this, cx| {
                while woken.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            });
        }
        let image = {
            let mut state = picture.state();
            let new =
                (state.latest.as_mut()).is_some_and(|l| !std::mem::replace(&mut l.shown, true));
            state.stats.shown += u64::from(new);
            state.latest.as_ref().map(|latest| latest.image.clone())
        };
        if image == self.image {
            return;
        }
        if let Some(old) = std::mem::replace(&mut self.image, image) {
            // For every window: gpui keeps it while a frame on screen has it.
            cx.drop_image(old, Some(window));
        }
    }
}
