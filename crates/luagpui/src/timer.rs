//! `gpui.uv.new_timer()`: a timer handle like Neovim's `vim.uv.new_timer()`.
//!
//! ```lua
//! local t = gpui.uv.new_timer()
//! t:start(1000, 500, function() ... end)  -- after 1 s, then every 500 ms
//! t:stop()                                -- can be started again
//! t:close()                               -- stops it for good
//! ```
//!
//! A running timer is a gpui foreground task owned by
//! [`crate::async_api::AsyncState`], so (as in luv) it keeps running when the
//! Lua handle is no longer referenced; `stop`/`close` drop the task, which
//! cancels it. A generation counter makes a `start` that is still queued (the
//! task is spawned at the next flush) a no-op once `stop`, `close` or another
//! `start` has followed it.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gpui::App;
use mlua::{Function, Lua, Table, UserData, UserDataMethods};

use crate::api::{located, push};
use crate::async_api;
use crate::element::rt_err;
use crate::runtime::{Command, Runtime};

pub(crate) fn install(lua: &Lua, uv: &Table) -> mlua::Result<()> {
    uv.set(
        "new_timer",
        lua.create_function(|lua, ()| {
            Ok(LuaTimer(Rc::new(TimerInner {
                id: async_api::alloc_id(lua),
                state: RefCell::default(),
            })))
        })?,
    )
}

#[derive(Default)]
struct TimerState {
    callback: Option<Function>,
    generation: u64,
    active: bool,
    closed: bool,
}

struct TimerInner {
    id: u64,
    state: RefCell<TimerState>,
}

/// The Lua timer handle.
pub struct LuaTimer(Rc<TimerInner>);

impl UserData for LuaTimer {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method(
            "start",
            |lua, this, (timeout, repeat, callback): (u64, u64, Function)| {
                this.start(lua, timeout, repeat, callback)
                    .map_err(|e| located(lua, e))
            },
        );
        methods.add_method("stop", |lua, this, ()| {
            this.stop(lua);
            Ok(())
        });
        methods.add_method("close", |lua, this, ()| {
            this.stop(lua);
            let callback = {
                let mut state = this.0.state.borrow_mut();
                state.closed = true;
                state.callback.take()
            };
            drop(callback);
            Ok(())
        });
        methods.add_method("is_active", |_, this, ()| Ok(this.0.state.borrow().active));
        methods.add_method("is_closing", |_, this, ()| Ok(this.0.state.borrow().closed));
    }
}

impl LuaTimer {
    fn start(&self, lua: &Lua, timeout: u64, repeat: u64, callback: Function) -> mlua::Result<()> {
        let generation = {
            let mut state = self.0.state.borrow_mut();
            if state.closed {
                return Err(rt_err("timer:start: the timer is closed".into()));
            }
            state.generation += 1;
            state.active = true;
            state.callback = Some(callback);
            state.generation
        };
        // Restarting replaces the running schedule.
        async_api::cancel_task(lua, self.0.id);
        let rt = Runtime::from_lua(lua).ok_or_else(|| rt_err("not a LuaGPUI state".into()))?;
        let inner = self.0.clone();
        push(
            lua,
            Command::App(Box::new(move |cx| {
                spawn(rt, inner, generation, timeout, repeat, cx)
            })),
        );
        Ok(())
    }

    fn stop(&self, lua: &Lua) {
        {
            let mut state = self.0.state.borrow_mut();
            state.generation += 1;
            state.active = false;
        }
        async_api::cancel_task(lua, self.0.id);
    }
}

fn spawn(
    rt: Runtime,
    inner: Rc<TimerInner>,
    generation: u64,
    timeout: u64,
    repeat: u64,
    cx: &mut App,
) {
    if inner.state.borrow().generation != generation {
        return; // stopped, closed or restarted before this ran
    }
    async_api::ensure_quit_hook(&rt, cx);
    let id = inner.id;
    let lua = rt.lua.clone();
    let task = cx.spawn(async move |cx| {
        let mut delay = timeout;
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            let callback = {
                let mut state = inner.state.borrow_mut();
                if state.generation != generation {
                    return;
                }
                if repeat == 0 {
                    state.active = false;
                }
                state.callback.clone()
            };
            if let Some(callback) = callback {
                cx.update(|cx| rt.call_async("timer callback", &callback, (), cx));
            }
            // The callback may have stopped or restarted the timer.
            if inner.state.borrow().generation != generation {
                return;
            }
            if repeat == 0 {
                // One-shot: done. Removing our own task is fine: we return now.
                async_api::cancel_task(&rt.lua, id);
                return;
            }
            delay = repeat;
        }
    });
    async_api::insert_task(&lua, id, task);
}
