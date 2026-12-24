//! A renderer written in Rust, in a window written in Lua.
//!
//! The renderer (`torus.rs`, on the CPU) has a thread of its own. It draws when
//! something changed: the camera, a setting, or the size of the picture. Its frames
//! go to the window through a [`LivePicture`], without calling Lua. The window
//! (`app/init.lua`) shows the picture between ordinary elements, and tells the
//! renderer about the mouse and the sliders.
//!
//! ```sh
//! cargo run --release -p live-picture
//! ```

mod torus;

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use luagpui::mlua::{Error, Function, Lua, Result, Table, Value};
use luagpui::{Host, LivePicture, PictureSize, PixelFormat};
use torus::Scene;

/// While the shape turns by itself.
const FRAME: Duration = Duration::from_micros(16_667);

/// What the renderer's thread is told.
enum Message {
    Size(Option<PictureSize>),
    /// Turn the camera, in radians.
    Orbit(f32, f32),
    /// Multiply the distance.
    Zoom(f32),
    Set {
        thickness: f32,
        hue: f32,
        spin: bool,
        draft: bool,
    },
    /// Report the milliseconds that each frame took.
    Report(luagpui::Sender<f64>),
}

fn main() {
    Host::new()
        .init(concat!(env!("CARGO_MANIFEST_DIR"), "/app/init.lua"))
        .module("renderer", renderer)
        .run();
}

/// `require("renderer")`.
fn renderer(lua: &Lua) -> Result<Table> {
    let view = LivePicture::new();
    let (to_thread, messages) = channel();
    let sizes = to_thread.clone();
    view.on_resize(move |size| send(&sizes, Message::Size(size)));
    let frames = view.clone();
    std::thread::Builder::new()
        .name("renderer".into())
        .spawn(move || render(&messages, &frames))
        .map_err(Error::external)?;

    let m = lua.create_table()?;
    m.set("view", view)?;
    let to = to_thread.clone();
    let orbit = move |_: &Lua, (x, y)| {
        send(&to, Message::Orbit(x, y));
        Ok(())
    };
    m.set("orbit", lua.create_function(orbit)?)?;
    let to = to_thread.clone();
    let zoom = move |_: &Lua, factor| {
        send(&to, Message::Zoom(factor));
        Ok(())
    };
    m.set("zoom", lua.create_function(zoom)?)?;
    let to = to_thread.clone();
    let set = move |_: &Lua, settings: Table| {
        let message = Message::Set {
            thickness: settings.get("thickness")?,
            hue: settings.get("hue")?,
            spin: settings.get("spin")?,
            draft: settings.get("draft")?,
        };
        send(&to, message);
        Ok(())
    };
    m.set("set", lua.create_function(set)?)?;
    // From the thread to Lua: `f(milliseconds)` for every frame.
    let on_frame = move |lua: &Lua, f: Function| {
        let frames = luagpui::channel(lua, move |_, ms: f64| f.call::<Value>(ms))?;
        send(&to_thread, Message::Report(frames));
        Ok(())
    };
    m.set("on_frame", lua.create_function(on_frame)?)?;
    Ok(m)
}

fn send(to: &Sender<Message>, message: Message) {
    // Fails only if the thread is gone, which it isn't before the app.
    let _ = to.send(message);
}

fn render(messages: &Receiver<Message>, view: &LivePicture) {
    let mut scene = Scene::default();
    let (mut size, mut report) = (None, None);
    let (mut spin, mut draft) = (false, false);
    // Whether the last frame was a small one, to be followed by a sharp one.
    let mut blurry = false;
    let mut started = Instant::now();
    loop {
        let wait = match (spin && size.is_some(), blurry) {
            (true, _) => Some(FRAME.saturating_sub(started.elapsed())),
            (false, true) => Some(Duration::from_millis(120)),
            (false, false) => None,
        };
        let first = match wait {
            Some(wait) => match messages.recv_timeout(wait) {
                Err(RecvTimeoutError::Disconnected) => return,
                message => message.ok(),
            },
            None => match messages.recv() {
                Err(_) => return,
                message => message.ok(),
            },
        };
        let mut moving = spin;
        // Everything that has come in since the last frame makes one new frame.
        for message in first.into_iter().chain(messages.try_iter()) {
            match message {
                Message::Size(new) => size = new,
                Message::Orbit(x, y) => {
                    scene.orbit(x, y);
                    moving = true;
                }
                Message::Zoom(factor) => {
                    scene.zoom(factor);
                    moving = true;
                }
                Message::Set {
                    thickness,
                    hue,
                    spin: spins,
                    draft: drafts,
                } => {
                    (scene.thickness, scene.hue) = (thickness, hue);
                    (spin, draft) = (spins, drafts);
                }
                Message::Report(to) => report = Some(to),
            }
        }
        if spin {
            scene.orbit(started.elapsed().min(2 * FRAME).as_secs_f32() * 0.7, 0.);
        }
        started = Instant::now();
        // Not visible: nothing to draw.
        let Some(PictureSize { width, height, .. }) = size else {
            blurry = false;
            continue;
        };
        // The window stretches a smaller frame over the element.
        blurry = draft && moving;
        let divisor = if blurry { 2 } else { 1 };
        let (width, height) = ((width / divisor).max(1), (height / divisor).max(1));
        let pixels = scene.draw(width as usize, height as usize);
        if let Err(e) = view.push(PixelFormat::Rgba8, width, height, pixels) {
            eprintln!("live-picture: {e}");
        }
        if let Some(report) = &report {
            report.send(started.elapsed().as_secs_f64() * 1e3);
        }
    }
}
