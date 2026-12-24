//! [`channel`]: from the host's threads to Lua.

use futures::StreamExt;
use futures::channel::mpsc::{self, UnboundedSender};
use mlua::{IntoLua, Lua};

use crate::async_api;
use crate::element::rt_err;
use crate::runtime::{Command, Runtime};

/// Sends messages to the function given to [`channel`], from any thread.
pub struct Sender<T>(UnboundedSender<T>);

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Sender<T> {
    /// Queues a message, and doesn't wait. Returns `false` if nobody is going to
    /// get it, because the app quits.
    pub fn send(&self, message: T) -> bool {
        self.0.unbounded_send(message).is_ok()
    }
}

/// Makes a way from the host's threads to Lua: `receive` gets each message on the
/// main thread, in the order they were sent, and may use Lua there.
///
/// It is treated like Lua's own async callbacks. Every Lua window renders again,
/// unless `receive` returns `false`, which is right if it only sets fields of a
/// `gpui.store`. An error goes to stderr. What it queues, such as opening a window,
/// is done right after it.
///
/// Call it from a host module or function. It ends when every [`Sender`] is gone.
///
/// ```no_run
/// # use luagpui::Host;
/// Host::new().function("watch_progress", |lua, f: luagpui::mlua::Function| {
///     let progress = luagpui::channel(lua, move |_, done: f64| {
///         f.call::<luagpui::mlua::Value>(done)
///     })?;
///     std::thread::spawn(move || {
///         for i in 1..=10 {
///             progress.send(f64::from(i) / 10.);
///         }
///     });
///     Ok(())
/// });
/// ```
pub fn channel<T: 'static, R: IntoLua>(
    lua: &Lua,
    receive: impl Fn(&Lua, T) -> mlua::Result<R> + 'static,
) -> mlua::Result<Sender<T>> {
    let rt = Runtime::from_lua(lua)
        .ok_or_else(|| rt_err("luagpui::channel: not a LuaGPUI Lua state".into()))?;
    let (sender, mut messages) = mpsc::unbounded();
    let start = Command::App(Box::new(move |cx| {
        async_api::ensure_quit_hook(&rt, cx);
        let lua = rt.lua.clone();
        let id = async_api::alloc_id(&lua);
        let task = cx.spawn(async move |cx| {
            while let Some(message) = messages.next().await {
                cx.update(|cx| {
                    let result = receive(&rt.lua, message).and_then(|r| r.into_lua(&rt.lua));
                    rt.async_done("luagpui::channel", result, cx);
                });
            }
            // Removing our own task is fine: we return now.
            async_api::cancel_task(&rt.lua, id);
        });
        async_api::insert_task(&lua, id, task);
    }));
    crate::api::push(lua, start);
    Ok(Sender(sender))
}
