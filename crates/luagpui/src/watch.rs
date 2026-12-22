//! File watching for hot reload ([`Host::watch`](crate::Host::watch),
//! `luagpui --watch`).
//!
//! `notify` watches the runtime path on its own thread and only sends changed
//! paths over a channel. A foreground task gathers a burst of them (an editor
//! writes a file in several steps, a checkout writes many files) and hands it
//! to [`crate::reload`] on the main thread.

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use futures::{FutureExt, StreamExt, select_biased};
use gpui::{App, BackgroundExecutor};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use crate::async_api;
use crate::reload::Target;
use crate::runtime::{Runtime, print_err};

/// A burst of changes ends when nothing changed for this long.
pub(crate) const DEBOUNCE: Duration = Duration::from_millis(80);

/// The watched directories of the runtime path.
struct Dirs {
    watcher: RecommendedWatcher,
    watched: HashSet<PathBuf>,
}

impl Dirs {
    /// Watches the directories Lua files are loaded from. The root itself is
    /// not watched recursively: it may hold much else (a build directory).
    /// Called again after each burst, for directories created since.
    fn add(&mut self, runtime_paths: &[PathBuf]) {
        for root in runtime_paths {
            for (dir, mode) in [
                (root.clone(), RecursiveMode::NonRecursive),
                (root.join("lua"), RecursiveMode::Recursive),
                (root.join("plugin"), RecursiveMode::NonRecursive),
            ] {
                if !dir.is_dir() {
                    // Watch it again if it comes back.
                    self.watched.remove(&dir);
                } else if self.watched.insert(dir.clone())
                    && let Err(e) = self.watcher.watch(&dir, mode)
                {
                    print_err!("luagpui: cannot watch {}: {e}", dir.display());
                }
            }
        }
    }
}

/// Lua files, and the directories [`Dirs::add`] looks for.
fn is_relevant(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "lua")
        || path
            .file_name()
            .is_some_and(|n| n == "lua" || n == "plugin")
}

/// Waits for a change, then until [`DEBOUNCE`] passes without another one.
/// `None` when the channel is closed.
pub(crate) async fn next_burst(
    changes: &mut UnboundedReceiver<PathBuf>,
    executor: &BackgroundExecutor,
) -> Option<Vec<PathBuf>> {
    next_burst_within(changes, executor, None).await
}

/// [`next_burst`], but a burst also ends after `limit`, so that a file that
/// keeps changing is still reported.
pub(crate) async fn next_burst_within(
    changes: &mut UnboundedReceiver<PathBuf>,
    executor: &BackgroundExecutor,
    limit: Option<Duration>,
) -> Option<Vec<PathBuf>> {
    let mut paths = BTreeSet::from([changes.next().await?]);
    let mut over = match limit {
        Some(limit) => executor.timer(limit).boxed(),
        None => futures::future::pending().boxed(),
    }
    .fuse();
    loop {
        let mut quiet = executor.timer(DEBOUNCE).fuse();
        select_biased! {
            _ = over => break,
            path = changes.next() => match path {
                Some(path) => drop(paths.insert(path)),
                None => break,
            },
            _ = quiet => break,
        }
    }
    Some(paths.into_iter().collect())
}

/// A watcher that sends the changed paths that are `relevant` over a channel.
pub(crate) fn changes(
    relevant: impl Fn(&Path) -> bool + Send + 'static,
) -> notify::Result<(RecommendedWatcher, UnboundedReceiver<PathBuf>)> {
    let (tx, rx) = unbounded();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        // On notify's thread: only send paths.
        match event {
            Ok(event) if !event.kind.is_access() => {
                for path in event.paths.into_iter().filter(|p| relevant(p)) {
                    // Fails only when nothing listens any more.
                    let _ = tx.unbounded_send(path);
                }
            }
            Ok(_) => {}
            Err(e) => print_err!("luagpui: watching files: {e}"),
        }
    })?;
    Ok((watcher, rx))
}

impl Runtime {
    /// Watches the runtime path and reloads Lua files when they change, until
    /// the app quits. [`Host::watch`](crate::Host::watch) does this at
    /// startup; call it yourself only on a runtime made with
    /// [`Host::build`](crate::Host::build). If watching can't start, that is
    /// printed to stderr and the app goes on without it.
    pub fn watch(&self, cx: &mut App) {
        let (mut dirs, rx) = match changes(is_relevant) {
            Ok((watcher, rx)) => (
                Dirs {
                    watcher,
                    watched: HashSet::new(),
                },
                rx,
            ),
            Err(e) => {
                print_err!("luagpui: cannot watch files: {e}");
                return;
            }
        };
        dirs.add(&self.runtime_paths());
        let rt = self.clone();
        self.reload_on(rx, move || dirs.add(&rt.runtime_paths()), cx);
    }

    /// Reloads for each burst of paths on `changes`, after calling
    /// `before_reload`.
    pub(crate) fn reload_on(
        &self,
        mut changes: UnboundedReceiver<PathBuf>,
        mut before_reload: impl FnMut() + 'static,
        cx: &mut App,
    ) {
        async_api::ensure_quit_hook(self, cx);
        let rt = self.clone();
        let task = cx.spawn(async move |cx| {
            let executor = cx.background_executor().clone();
            while let Some(paths) = next_burst(&mut changes, &executor).await {
                before_reload();
                cx.update(|cx| rt.reload_target(Target::Changed(paths), cx));
            }
        });
        async_api::insert_task(&self.lua, async_api::alloc_id(&self.lua), task);
    }
}
