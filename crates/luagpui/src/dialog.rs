//! `gpui.dialog`: the system's file dialogs and message boxes.
//!
//! ```text
//! gpui.dialog.open(opts?, cb?)            opts: files, directories, multiple, prompt
//! gpui.dialog.save(opts?, cb?)            opts: dir, name
//! gpui.dialog.message(text, opts?, cb?)   opts: detail, level, buttons, cancel, win
//! ```
//!
//! They have the two forms of [`crate::yielding`]. A cancelled dialog has
//! neither a result nor an error; one that couldn't be shown has an error.
//!
//! gpui can't close a dialog. If nobody waits for its answer any more (the
//! component is gone, the app quits), it is ignored.

use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::channel::oneshot;
use futures::future::{Either, select};
use gpui::{AnyWindowHandle, App, AsyncApp, PathPromptOptions, PromptButton, PromptLevel};
use mlua::{Lua, Table, Value};

use crate::fs::{error_value, to_bytes};
use crate::overlay::target;
use crate::runtime::{Runtime, WindowId};
use crate::text;
use crate::yielding::{Answer, Args, function};

/// How a dialog ended: with a choice, dismissed (`None`), or it failed.
pub(crate) type Outcome<T> = Result<Option<T>, Failure>;

#[derive(Debug)]
pub(crate) struct Failure {
    code: &'static str,
    pub(crate) message: String,
}

impl Failure {
    fn window(message: String) -> Self {
        Self {
            code: "ENOWINDOW",
            message,
        }
    }
}

/// `value` makes the result and the extra value of a choice.
fn answer<T>(
    lua: &Lua,
    outcome: Outcome<T>,
    value: impl FnOnce(T) -> mlua::Result<(Value, Value)>,
) -> mlua::Result<Answer> {
    match outcome {
        Ok(Some(choice)) => value(choice).map(|(result, extra)| (None, result, extra)),
        Ok(None) => Ok((None, Value::Nil, Value::Nil)),
        Err(Failure { code, message }) => {
            let err = error_value(lua, code, &message, None)?;
            Ok((Some(err), Value::Nil, Value::Nil))
        }
    }
}

/// Waits for the answer of a file dialog. `E` is gpui's `anyhow::Error`.
pub(crate) async fn picked<T, E: std::fmt::Display>(
    receiver: oneshot::Receiver<Result<Option<T>, E>>,
) -> Outcome<T> {
    let message = match receiver.await {
        Ok(Ok(choice)) => return Ok(choice),
        Ok(Err(e)) => format!("{e:#}"),
        Err(oneshot::Canceled) => "the dialog went away without an answer".into(),
    };
    Err(Failure {
        code: "UNKNOWN",
        message,
    })
}

fn path_value(lua: &Lua, path: &Path) -> mlua::Result<Value> {
    lua.create_string(to_bytes(path)).map(Value::String)
}

// ---------------------------------------------------------------------------
// File dialogs
// ---------------------------------------------------------------------------

fn parse_open(args: &mut Args) -> mlua::Result<PathPromptOptions> {
    let mut options = PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    };
    args.opts(|args, key, value| {
        match key {
            "files" => options.files = args.boolean("opts.files", value)?,
            "directories" => options.directories = args.boolean("opts.directories", value)?,
            "multiple" => options.multiple = args.boolean("opts.multiple", value)?,
            "prompt" => options.prompt = Some(args.text("opts.prompt", value)?.into()),
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    if !options.files && !options.directories {
        return Err(args.error("opts.files and opts.directories can't both be false"));
    }
    Ok(options)
}

fn open(
    rt: &Runtime,
    options: PathPromptOptions,
    cx: &mut App,
) -> impl Future<Output = mlua::Result<Answer>> + use<> {
    let receiver = cx.prompt_for_paths(options);
    let lua = rt.lua.clone();
    async move {
        let outcome = picked(receiver).await;
        // An empty selection is none.
        let outcome = outcome.map(|paths| paths.filter(|paths| !paths.is_empty()));
        answer(&lua, outcome, |paths: Vec<PathBuf>| {
            let paths: mlua::Result<Vec<_>> = paths.iter().map(|p| path_value(&lua, p)).collect();
            let list = lua.create_sequence_from(paths?)?;
            Ok((Value::Table(list), Value::Nil))
        })
    }
}

#[derive(Default)]
struct Save {
    /// Absolute, or empty: the system chooses.
    dir: PathBuf,
    name: Option<String>,
}

fn parse_save(args: &mut Args) -> mlua::Result<Save> {
    let mut save = Save::default();
    args.opts(|args, key, value| {
        match key {
            "dir" => {
                let Value::String(dir) = value else {
                    return Err(args.expected("opts.dir", "a string", value));
                };
                // The system would silently ignore a relative one.
                save.dir = std::path::absolute(text::path(dir))
                    .map_err(|e| args.error(format!("opts.dir: {e}")))?;
            }
            "name" => {
                let name = args.text("opts.name", value)?;
                if name.contains('/') {
                    let message = format!("opts.name must be a file name, not a path: '{name}'");
                    return Err(args.error(message));
                }
                save.name = Some(name);
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    Ok(save)
}

fn save(
    rt: &Runtime,
    save: Save,
    cx: &mut App,
) -> impl Future<Output = mlua::Result<Answer>> + use<> {
    let receiver = cx.prompt_for_new_path(&save.dir, save.name.as_deref());
    let lua = rt.lua.clone();
    async move {
        answer(&lua, picked(receiver).await, |path| {
            Ok((path_value(&lua, &path)?, Value::Nil))
        })
    }
}

// ---------------------------------------------------------------------------
// Message boxes
// ---------------------------------------------------------------------------

struct Message {
    text: String,
    detail: Option<String>,
    level: PromptLevel,
    buttons: Vec<String>,
    /// The button (from 0) that escape presses.
    cancel: Option<usize>,
    win: Option<WindowId>,
}

fn parse_message(args: &mut Args) -> mlua::Result<Message> {
    let text = args.next();
    let mut message = Message {
        text: args.text("text", &text)?,
        detail: None,
        level: PromptLevel::Info,
        buttons: vec!["OK".into()],
        cancel: None,
        win: None,
    };
    let mut cancel = None;
    args.opts(|args, key, value| {
        match key {
            "detail" => message.detail = Some(args.text("opts.detail", value)?),
            "level" => {
                message.level = match args.text("opts.level", value)?.as_str() {
                    "info" => PromptLevel::Info,
                    "warning" => PromptLevel::Warning,
                    "critical" => PromptLevel::Critical,
                    other => {
                        return Err(args.error(format!(
                            "opts.level must be \"info\", \"warning\" or \"critical\", got '{other}'"
                        )));
                    }
                }
            }
            "buttons" => {
                let Value::Table(list) = value else {
                    return Err(args.expected("opts.buttons", "a list of strings", value));
                };
                let labels = list.sequence_values::<Value>();
                let labels = labels.map(|label| args.text("every button", &label?));
                message.buttons = labels.collect::<mlua::Result<_>>()?;
                if message.buttons.is_empty() {
                    return Err(args.error("opts.buttons must have at least one button"));
                }
            }
            "cancel" => match value {
                Value::Integer(i) => cancel = Some(*i),
                other => return Err(args.expected("opts.cancel", "the number of a button", other)),
            },
            "win" => {
                let win = value.as_integer().and_then(|n| WindowId::try_from(n).ok());
                let expected = || args.expected("opts.win", "a window handle", value);
                message.win = Some(win.ok_or_else(expected)?);
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    let count = message.buttons.len();
    message.cancel = match cancel {
        Some(i) => {
            let index = usize::try_from(i).ok().and_then(|i| i.checked_sub(1));
            let index = index.filter(|index| *index < count);
            Some(index.ok_or_else(|| {
                args.error(format!("opts.cancel is {i}, but there are {count} buttons"))
            })?)
        }
        None => message.buttons.iter().position(|label| label == "Cancel"),
    };
    Ok(message)
}

fn message(
    rt: &Runtime,
    message: Message,
    cx: &mut App,
) -> impl Future<Output = mlua::Result<Answer>> + use<> {
    // The window that is active now, not when the dialog appears.
    let win = target(rt, message.win, cx).map_err(Failure::window);
    let rt = rt.clone();
    let mut cx = cx.to_async();
    async move {
        let outcome = match win {
            Ok(win) => ask(&rt, win, &message, &mut cx).await,
            Err(e) => Err(e),
        };
        answer(&rt.lua, outcome, |index| {
            let label = message.buttons.get(index).map(|b| rt.lua.create_string(b));
            let label = label.transpose()?.map_or(Value::Nil, Value::String);
            Ok((Value::Integer(index as i64 + 1), label))
        })
    }
}

/// The gpui window of `win`, once gpui has opened it.
async fn opened(rt: &Runtime, win: WindowId, cx: &AsyncApp) -> Result<AnyWindowHandle, Failure> {
    loop {
        {
            let shared = rt.shared.borrow();
            if !shared.usable_windows().contains(&win) {
                return Err(Failure::window(format!("window {win} is closed")));
            }
            if let Some((window, _)) = shared.window(win) {
                return Ok(window);
            }
        }
        let executor = cx.background_executor();
        executor.timer(Duration::from_millis(10)).await;
    }
}

/// Shows the message box; the index of the button that was pressed. `None` if
/// the window was closed instead.
async fn ask(rt: &Runtime, win: WindowId, message: &Message, cx: &mut AsyncApp) -> Outcome<usize> {
    let window = opened(rt, win, cx).await?;
    let buttons = message.buttons.iter().enumerate().map(|(i, label)| {
        if message.cancel == Some(i) {
            PromptButton::cancel(label.clone())
        } else {
            PromptButton::new(label.clone())
        }
    });
    let buttons: Vec<PromptButton> = buttons.collect();
    // Not every platform answers when the window goes away.
    let (closed_tx, closed) = oneshot::channel();
    let mut closed_tx = Some(closed_tx);
    let subscription = cx.update(|cx| {
        cx.on_window_closed(move |_, id| {
            if id == window.window_id()
                && let Some(tx) = closed_tx.take()
            {
                let _ = tx.send(());
            }
        })
    });
    let answer = window
        .update(cx, |_, window, cx| {
            let detail = message.detail.as_deref();
            window.prompt(message.level, &message.text, detail, &buttons, cx)
        })
        .map_err(|_| Failure::window(format!("window {win} is closed")))?;
    // Not part of this future, which is dropped if nobody waits for the answer
    // any more: `gpui.api.quit` has to know about the box as long as it is there.
    let open = crate::window::BoxOpen::new(rt, window);
    let (tx, rx) = oneshot::channel();
    cx.spawn(async move |_| {
        let _kept = (open, subscription);
        let index = match select(answer, closed).await {
            Either::Left((index, _)) => index.ok(),
            Either::Right(_) => None,
        };
        let _ = tx.send(index);
    })
    .detach();
    Ok(rx.await.ok().flatten())
}

/// Installs `gpui.dialog`. Needs `gpui.async`.
pub(crate) fn install(lua: &Lua, gpui: &Table) -> mlua::Result<()> {
    let dialog = lua.create_table()?;
    dialog.set(
        "open",
        function(lua, gpui, "gpui.dialog.open", parse_open, open)?,
    )?;
    dialog.set(
        "save",
        function(lua, gpui, "gpui.dialog.save", parse_save, save)?,
    )?;
    dialog.set(
        "message",
        function(lua, gpui, "gpui.dialog.message", parse_message, message)?,
    )?;
    gpui.set("dialog", dialog)
}
