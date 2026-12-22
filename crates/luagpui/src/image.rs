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
//! The note is in the entry, not in the element: a component that didn't
//! re-render still has its old element, and must not bring the old picture
//! back.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

use gpui::{App, ImageCacheError, ImageCacheItem, RenderImage, Resource, SharedUri, Window};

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

/// The images by source. Part of [`crate::runtime::Shared`].
#[derive(Default)]
pub(crate) struct Images {
    entries: HashMap<ImgSource, Entry>,
    last_load: u64,
}

#[derive(Default)]
struct Entry {
    /// The file when Lua last built an element with it.
    stamp: Option<Stamp>,
    load: Option<Load>,
    /// The picture before `load`, drawn until that is done.
    previous: Option<Arc<RenderImage>>,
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

impl Images {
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
            Some((id, Err(e))) => Status::Failed(id, e.to_string()),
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
    let Images { entries, last_load } = &mut shared.images;
    let entry = entries.entry(source.clone()).or_default();
    // A running load is left to finish even if the file has changed since:
    // other windows may be waiting for it.
    let stale = |load: &Load| load.stamp != entry.stamp && load.item.get().is_some();
    if entry.load.as_ref().is_none_or(stale) {
        entry.previous = entry.picture();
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
    if let Some(previous) = entry.previous.take() {
        cx.drop_image(previous, Some(window));
    }
    loaded
}
