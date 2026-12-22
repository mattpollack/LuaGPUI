//! The images `gpui.ui.img` draws: loading, reloading and errors.
//!
//! gpui's own cache is keyed by path alone and never forgets, so an
//! overwritten file would keep its old picture. [`Images`] takes its place
//! (through `ImageSource::Custom`; gpui still reads and decodes the files, off
//! the main thread). It has one entry per source. `gpui.ui.img` notes the
//! file's modification time and size there each time Lua builds the element;
//! when they differ from those of the loaded picture, the next frame loads the
//! file again. The old picture is drawn until then, and then freed, so an
//! entry holds at most two pictures however often its file changes.
//!
//! **Memory.** Decoded pictures (and their GPU textures) are kept under a limit
//! of decoded bytes (width × height × 4, all frames), 256 MB unless
//! [`Images::set_max_bytes`] says otherwise. At the end of a window's frame
//! ([`Images::end_frame`]) the least recently used pictures go until the rest
//! fits: `App::drop_image` frees their textures and the entry forgets the
//! picture, so showing the image again loads it again. A picture that a window
//! drew in its last frame is never evicted, even if that exceeds the limit.
//!
//! The note is in the entry, not in the element: a component that didn't
//! re-render still has its old element, and must not bring the old picture
//! back.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{
    App, ImageCacheError, ImageCacheItem, RenderImage, Resource, SharedUri, Window, WindowId,
};

use crate::element::ImgSource;
use crate::runtime::SharedRef;

/// Identifies a version of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

impl Stamp {
    /// `None` if there is no such file, or for a URL.
    fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: meta.modified().ok(),
            len: meta.len(),
        })
    }
}

/// The default limit of decoded bytes.
pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024 * 1024;

/// The images by source. Part of [`crate::runtime::Shared`].
pub(crate) struct Images {
    entries: HashMap<ImgSource, Entry>,
    last_load: u64,
    max_bytes: u64,
    /// Counts uses, for least-recently-used.
    clock: u64,
    /// Whether the decoded bytes may have grown since the last check.
    dirty: bool,
    /// What each window is drawing in the frame in progress.
    drawing: HashMap<WindowId, HashSet<ImgSource>>,
    /// What each window drew in its last complete frame: not evicted.
    shown: HashMap<WindowId, HashSet<ImgSource>>,
    /// Svg files by path, read again when the file changes.
    svgs: HashMap<PathBuf, (Stamp, Arc<[u8]>)>,
}

impl Default for Images {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            last_load: 0,
            max_bytes: DEFAULT_MAX_BYTES,
            clock: 0,
            dirty: false,
            drawing: HashMap::new(),
            shown: HashMap::new(),
            svgs: HashMap::new(),
        }
    }
}

#[derive(Default)]
struct Entry {
    /// The file when Lua last built an element with it.
    stamp: Option<Stamp>,
    load: Option<Load>,
    /// The picture before `load`, drawn until that is done.
    previous: Option<Arc<RenderImage>>,
    /// Decoded bytes of the picture of `load`, once it is there.
    bytes: u64,
    /// `Images::clock` when it was last drawn.
    used: u64,
}

struct Load {
    id: u64,
    stamp: Option<Stamp>,
    item: ImageCacheItem,
    reported: bool,
}

type Loaded = Result<Arc<RenderImage>, ImageCacheError>;

/// What the next frame can draw.
pub(crate) enum Status {
    Loading,
    Ready,
    /// The number of the failed load, and why it failed.
    Failed(u64, String),
}

/// Decoded bytes of a picture, as gpui uploads it.
fn decoded_bytes(image: &RenderImage) -> u64 {
    (0..image.frame_count())
        .map(|i| {
            let size = image.size(i);
            size.width.0.max(0) as u64 * size.height.0.max(0) as u64 * 4
        })
        .sum()
}

/// Why an image failed to load, for `on_error` and stderr.
fn explain(source: &ImgSource, stamp: Option<Stamp>, error: &ImageCacheError) -> String {
    match error {
        _ if stamp.is_some_and(|s| s.len == 0) => "the file is empty".into(),
        // gpui takes whatever isn't a bitmap format it knows for an svg, so
        // this is also the error for a broken png.
        ImageCacheError::Usvg(_) if !is_svg_name(source) => {
            "unknown image format: neither a bitmap (png, jpeg, ...) nor an svg".into()
        }
        // With the causes: the first message is just "decoding image".
        ImageCacheError::Other(e) => format!("{e:#}"),
        e => e.to_string(),
    }
}

/// Whether the name of a file or the path of a URL says that it is an svg.
fn is_svg_name(source: &ImgSource) -> bool {
    let extension = match source {
        ImgSource::Path(path) => path.extension(),
        ImgSource::Uri(uri) => {
            let uri: &str = uri.as_ref();
            let end = uri.find(['?', '#']).unwrap_or(uri.len());
            Path::new(&uri[..end]).extension()
        }
    };
    extension.is_some_and(|e| e.eq_ignore_ascii_case("svg") || e.eq_ignore_ascii_case("svgz"))
}

impl Images {
    /// Sets the limit of decoded bytes. Takes effect at the end of the next frame.
    pub(crate) fn set_max_bytes(&mut self, bytes: u64) {
        self.max_bytes = bytes;
        self.dirty = true;
    }

    #[cfg(test)]
    pub(crate) fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    /// The contents of an svg file. Reads it again when its size or
    /// modification time changed, so an overwritten icon shows its new
    /// drawing: gpui's own cache for svg files is keyed by path and never
    /// forgets, but svg data is keyed by its hash.
    pub(crate) fn svg(&mut self, path: &Path) -> Option<Arc<[u8]>> {
        let stamp = Stamp::of(path)?;
        match self.svgs.get(path) {
            Some((old, bytes)) if *old == stamp => Some(bytes.clone()),
            _ => {
                let bytes: Arc<[u8]> = std::fs::read(path).ok()?.into();
                self.svgs.insert(path.to_path_buf(), (stamp, bytes.clone()));
                Some(bytes)
            }
        }
    }

    /// Called at the end of a window's frame, with everything it drew:
    /// evicts pictures while over the limit.
    pub(crate) fn end_frame(&mut self, window: &mut Window, cx: &mut App) {
        let id = window.window_handle().window_id();
        let drawn = self.drawing.remove(&id).unwrap_or_default();
        self.shown.insert(id, drawn);
        let open: HashSet<WindowId> = cx.windows().iter().map(|w| w.window_id()).collect();
        self.shown.retain(|w, _| open.contains(w));
        self.drawing.retain(|w, _| open.contains(w));
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let mut total: u64 = self.entries.values().map(|e| e.bytes).sum();
        if total <= self.max_bytes {
            return;
        }
        let pinned = |s: &ImgSource, images: &Self| {
            images
                .shown
                .values()
                .chain(images.drawing.values())
                .any(|set| set.contains(s))
        };
        let mut candidates: Vec<(u64, ImgSource)> = self
            .entries
            .iter()
            .filter(|(s, e)| e.bytes > 0 && !pinned(s, self))
            .map(|(s, e)| (e.used, s.clone()))
            .collect();
        candidates.sort_by_key(|(used, _)| *used);
        for (_, source) in candidates {
            if total <= self.max_bytes {
                break;
            }
            let entry = self.entries.get_mut(&source).expect("candidate");
            total -= entry.bytes;
            entry.bytes = 0;
            let loaded = entry.load.take().and_then(|l| l.item.get()?.ok());
            let previous = entry.previous.take();
            for picture in loaded.into_iter().chain(previous) {
                cx.drop_image(picture, Some(window));
            }
        }
    }

    /// Notes the current version of a file.
    pub(crate) fn note(&mut self, source: &ImgSource) {
        if let ImgSource::Path(path) = source {
            self.entries.entry(source.clone()).or_default().stamp = Stamp::of(path);
        }
    }

    pub(crate) fn status(&self, source: &ImgSource) -> Status {
        let Some(entry) = self.entries.get(source) else {
            return Status::Loading;
        };
        let current = entry.load.as_ref().filter(|l| l.stamp == entry.stamp);
        match current.and_then(|load| Some((load.id, load.item.get()?))) {
            Some((_, Ok(_))) => Status::Ready,
            Some((id, Err(e))) => Status::Failed(id, explain(source, entry.stamp, &e)),
            // The old picture stays until the new one is there.
            None if entry.picture().is_some() => Status::Ready,
            None => Status::Loading,
        }
    }

    /// `true` once per failed load.
    pub(crate) fn report(&mut self, source: &ImgSource) -> bool {
        let load = self.entries.get_mut(source).and_then(|e| e.load.as_mut());
        load.is_some_and(|load| !std::mem::replace(&mut load.reported, true))
    }

    /// The decoded picture and the number of entries.
    #[cfg(test)]
    pub(crate) fn inspect(&self, source: &ImgSource) -> (Option<Arc<RenderImage>>, usize) {
        let picture = self.entries.get(source).and_then(Entry::picture);
        (picture, self.entries.len())
    }
}

impl Entry {
    fn picture(&self) -> Option<Arc<RenderImage>> {
        let loaded = self.load.as_ref().and_then(|load| load.item.get()?.ok());
        loaded.or_else(|| self.previous.clone())
    }
}

/// Gives gpui the picture to draw, and starts loading it if necessary. gpui
/// re-renders the current view when it is there.
pub(crate) fn load(
    shared: &SharedRef,
    source: &ImgSource,
    window: &mut Window,
    cx: &mut App,
) -> Option<Loaded> {
    let mut shared = shared.borrow_mut();
    let Images {
        entries,
        last_load,
        clock,
        dirty,
        drawing,
        ..
    } = &mut shared.images;
    *clock += 1;
    drawing
        .entry(window.window_handle().window_id())
        .or_default()
        .insert(source.clone());
    let entry = entries.entry(source.clone()).or_default();
    entry.used = *clock;
    // A running load is left to finish even if the file has changed since:
    // other windows may be waiting for it.
    let stale = |load: &Load| load.stamp != entry.stamp && load.item.get().is_some();
    if entry.load.as_ref().is_none_or(stale) {
        entry.previous = entry.picture();
        entry.bytes = 0;
        *last_load += 1;
        let resource = match source {
            ImgSource::Path(path) => Resource::from(path.clone()),
            ImgSource::Uri(uri) => Resource::from(SharedUri::from(uri.clone())),
        };
        entry.load = Some(Load {
            id: *last_load,
            stamp: entry.stamp,
            item: ImageCacheItem::new(&resource, cx),
            reported: false,
        });
    }
    let loaded = entry.load.as_ref()?.item.use_image(window);
    if loaded.is_none() {
        return entry.previous.clone().map(Ok);
    }
    if entry.bytes == 0
        && let Some(Ok(image)) = &loaded
    {
        entry.bytes = decoded_bytes(image);
        *dirty = true;
    }
    if let Some(previous) = entry.previous.take() {
        cx.drop_image(previous, Some(window));
    }
    loaded
}
