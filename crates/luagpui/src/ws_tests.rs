//! `gpui.ws`, against a server on 127.0.0.1 that the test starts itself.
//! Nothing here talks to another computer.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use tungstenite::handshake::derive_accept_key;
use tungstenite::protocol::{CloseFrame, Role, WebSocketConfig};
use tungstenite::{Bytes, Error, Message, WebSocket};

use crate::async_api::task_count;
use crate::host_tests::TempDir;
use crate::http_client::{Proxies, parse_ws_url};
use crate::http_tests::{Seen, Server, Test, wait_for};
use crate::runtime::take_reported;
use crate::ws_client::{End, Link, Request, start};

type Socket = WebSocket<TcpStream>;

/// Answers the handshake. `headers`: lines that end with `\r\n`.
fn upgrade<S: Read + Write>(request: &Seen, mut stream: S, headers: &str) -> WebSocket<S> {
    let accept = derive_accept_key(request.header("sec-websocket-key").unwrap().as_bytes());
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Accept: {accept}\r\n{headers}\r\n"
    );
    let _ = stream.write_all(head.as_bytes());
    let config = WebSocketConfig::default().max_frame_size(None);
    WebSocket::from_raw_socket(stream, Role::Server, Some(config))
}

/// Runs `talk` with every connection, which is closed after it.
fn talks(talk: impl Fn(&Seen, &mut Socket) + Send + Sync + 'static) -> Server {
    Server::new(move |request, stream| {
        let mut ws = upgrade(request, stream.try_clone().unwrap(), "");
        talk(request, &mut ws);
    })
}

/// Sends back what it gets, until the end.
fn echo(ws: &mut Socket) {
    while let Ok(message) = ws.read() {
        if matches!(message, Message::Text(_) | Message::Binary(_)) {
            let _ = ws.send(message);
        }
    }
}

/// Reads until the client closes; the code, or what happened instead.
fn hear_close(ws: &mut Socket) -> Result<u16, String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut code = Err("no close".to_string());
    while Instant::now() < deadline {
        match ws.read() {
            Ok(Message::Close(frame)) => code = Ok(frame.map_or(1005, |f| f.code.into())),
            Ok(_) => {}
            Err(Error::ConnectionClosed) => return code,
            Err(e) => return code.map_err(|_| e.to_string()),
        }
    }
    code
}

/// `Test`, where `url` is the address of the server, and `connect(url, opts)`
/// logs every callback in `log`.
fn test(server: &Server) -> Test {
    let t = Test::new(server);
    t.start(
        r#"
        url = base:gsub("http", "ws")
        log = {}
        local function add(...)
          local parts = { ... }
          for i = 1, select('#', ...) do parts[i] = tostring(parts[i]) end
          log[#log + 1] = table.concat(parts, " ")
        end
        function connect(url, opts)
          local o = {
            on_open = function(info) add("open", info.protocol) end,
            on_message = function(data, kind) add(kind, data) end,
            on_close = function(code, reason) ended = true add("close", code, reason) end,
            on_error = function(err) ended, failure = true, err add("error", err.code) end,
          }
          for key, value in pairs(opts or {}) do o[key] = value or nil end
          ws = gpui.ws.connect(url, o)
          return ws
        end
        "#,
    );
    t
}

fn log(t: &Test) -> Vec<String> {
    t.eval("log")
}

fn no_tasks(t: &Test) {
    wait_for("end of the task", || {
        t.cx.run_until_parked();
        task_count(t.rt.lua()) == 0
    });
    assert_eq!(take_reported(), Vec::<String>::new());
}

#[test]
fn callbacks_come_in_order_and_once() {
    let server = Server::new(|request, stream| {
        let headers = "Sec-WebSocket-Protocol: chat.v2\r\nX-Room: 7\r\n";
        let mut ws = upgrade(request, stream.try_clone().unwrap(), headers);
        ws.send(Message::text("hello")).unwrap();
        echo(&mut ws);
    });
    let t = test(&server);
    t.start(
        r#"
        connect(url .. "/live?room=7#part", {
          protocols = { "chat.v1", "chat.v2" },
          headers = { Authorization = "Bearer x", Cookie = "a=b" },
          on_open = function(info)
            log[#log + 1] = "open " .. info.protocol .. info.headers["X-Room"] .. ws:state()
            assert(ws.protocol == "chat.v2" and ws.headers["x-room"] == "7")
            assert(ws:send("text é"))
            assert(ws:send("\0\255\128", { binary = true }))
            assert(ws:send(""))
          end,
        })
        assert(ws:state() == "connecting" and ws.protocol == nil)
        "#,
    );
    t.wait_until("#log == 5");
    t.start("ws:close(4001, 'done') assert(ws:state() == 'closing')");
    t.wait_until("ended");
    assert_eq!(t.eval::<String>("ws:state()"), "closed");
    let expected = [
        "open chat.v27open",
        "text hello",
        "text text é",
        "binary <bytes>",
        "text ",
        "close 4001 done",
    ];
    t.start(r#"assert(log[4] == "binary \0\255\128") log[4] = "binary <bytes>""#);
    assert_eq!(log(&t), expected);
    no_tasks(&t);
    let seen = &server.seen()[0];
    assert_eq!(seen.line, "GET /live?room=7");
    let header = |name| seen.header(name).unwrap_or_default();
    assert_eq!(header("host"), format!("127.0.0.1:{}", server.port));
    assert_eq!(header("authorization"), "Bearer x");
    assert_eq!(header("cookie"), "a=b");
    assert_eq!(header("sec-websocket-protocol"), "chat.v1, chat.v2");
    let agent = concat!("luagpui/", env!("CARGO_PKG_VERSION"));
    assert_eq!(header("user-agent"), agent);
}

#[test]
fn the_user_agent_and_a_password_are_sent_as_by_http() {
    let server = talks(|_, _| {});
    let t = test(&server);
    t.run(
        r#"
        gpui.http.set_user_agent("")
        assert(gpui.ws.connect((url:gsub("//", "//user:p%%40ss@"))))
        gpui.http.set_user_agent("myapp/2")
        assert(gpui.ws.connect(url))
        assert(gpui.ws.connect(url, { headers = { ["User-Agent"] = "other" } }))
        "#,
    );
    let seen = server.seen();
    let auth = seen[0].header("authorization").unwrap();
    assert_eq!(auth, "Basic dXNlcjpwQHNz"); // user:p@ss
    let agents: Vec<_> = seen.iter().map(|s| s.header("user-agent")).collect();
    let expected = [None, Some("myapp/2"), Some("other")];
    assert_eq!(agents, expected.map(|name| name.map(str::to_string)));
}

#[test]
fn a_coroutine_connects_sends_and_receives() {
    let server = talks(|_, ws| echo(ws));
    let t = test(&server);
    t.run(
        r#"
        local ws, err = gpui.ws.connect(url)
        assert(ws and not err and ws:state() == "open")
        assert(ws.protocol == nil and ws.headers.upgrade == "websocket")
        for i = 1, 100 do assert(ws:send("m" .. i)) end
        ws:send("\0\255", { binary = true })
        for i = 1, 100 do
          local data, kind = ws:receive()
          assert(data == "m" .. i and kind == "text", data)
        end
        local data, kind = ws:receive()
        assert(data == "\0\255" and kind == "binary")
        ws:close()
        ws:close(4000, "too late")
        for _ = 1, 2 do
          local data, err = ws:receive()
          assert(data == nil and err.code == "ECLOSED", tostring(err))
          assert(err.close_code == 1000 and err.reason == "")
        end
        assert(ws:state() == "closed")
        "#,
    );
    no_tasks(&t);
}

#[test]
fn messages_wait_for_who_receives_them() {
    let server = talks(|_, ws| {
        for i in 1..=3 {
            ws.send(Message::text(i.to_string())).unwrap();
        }
        ws.close(Some(CloseFrame {
            code: 4002.into(),
            reason: "bye".into(),
        }))
        .unwrap();
        let _ = hear_close(ws);
    });
    let t = test(&server);
    // All of it is there before the first `receive`, the end too.
    t.start("connect(url, { on_message = false })");
    t.wait_until("ended");
    assert_eq!(log(&t), ["open nil", "close 4002 bye"]);
    t.run(
        r#"
        for i = 1, 3 do assert(ws:receive() == tostring(i)) end
        local data, err = ws:receive()
        assert(data == nil and err.close_code == 4002 and err.reason == "bye")
        "#,
    );
    // Two at once: each message goes to one of them.
    let server = talks(|_, ws| echo(ws));
    let t = test(&server);
    t.run(
        r#"
        local ws = assert(gpui.ws.connect(url))
        local got = {}
        for _ = 1, 2 do
          gpui.async.run(function()
            while true do
              local data = ws:receive()
              if not data then
                got.ended = (got.ended or 0) + 1
                if got.ended == 2 then return go_on() end
                return
              end
              assert(not got[data])
              got[data] = true
              got.n = (got.n or 0) + 1
              if got.n == 50 then go_on() end
            end
          end)
        end
        for i = 1, 50 do ws:send(tostring(i)) end
        gpui.async.await(function(resume) go_on = resume end)
        ws:close()
        gpui.async.await(function(resume) go_on = resume end)
        "#,
    );
}

#[test]
fn large_and_fragmented_messages_arrive_whole() {
    use tungstenite::protocol::frame::Frame;
    use tungstenite::protocol::frame::coding::{Data, OpCode};
    let server = talks(|_, ws| {
        let part = |data: &str, kind, last| {
            let data = Bytes::copy_from_slice(data.as_bytes());
            Message::Frame(Frame::message(data, OpCode::Data(kind), last))
        };
        // The "é" is cut in two.
        let e = Bytes::from_static(b"\xc3");
        let start = Frame::message(e, OpCode::Data(Data::Text), false);
        ws.send(Message::Frame(start)).unwrap();
        ws.send(Message::Ping("in between".into())).unwrap();
        let e = Bytes::from_static(b"\xa9");
        let next = Frame::message(e, OpCode::Data(Data::Continue), false);
        ws.send(Message::Frame(next)).unwrap();
        ws.send(part("nd", Data::Continue, true)).unwrap();
        echo(ws);
    });
    let t = test(&server);
    t.run(
        r#"
        local ws = assert(gpui.ws.connect(url))
        assert(ws:receive() == "énd")
        local big = ("0123456789abcde\n"):rep(5 * 65536) -- 5 MiB
        assert(ws:send(big) and ws:send(big, { binary = true }))
        assert(ws:buffered() > 0)
        assert(ws:receive() == big)
        local data, kind = ws:receive()
        assert(data == big and kind == "binary")
        assert(ws:buffered() == 0)
        "#,
    );
}

/// Sends `total` bytes before it reads anything, then counts what it gets.
fn stubborn(ws: &mut WebSocket<impl Read + Write>, total: usize) -> usize {
    for _ in 0..total / 65536 {
        ws.write(Message::binary(vec![7; 65536])).unwrap();
    }
    ws.flush().unwrap();
    let mut got = 0;
    while got < 8 << 20 {
        got += ws.read().unwrap().len();
    }
    got
}

#[test]
fn both_sides_can_send_a_lot_at_once() {
    let server = talks(|_, ws| {
        let got = stubborn(ws, 32 << 20);
        ws.send(Message::text(got.to_string())).unwrap();
        let _ = hear_close(ws);
    });
    let t = test(&server);
    t.run(
        r#"
        local ws = assert(gpui.ws.connect(url))
        for _ = 1, 8 do assert(ws:send(("x"):rep(2^20), { binary = true })) end
        local got = 0
        while true do
          local data, kind = ws:receive()
          if kind ~= "binary" then assert(data == tostring(8 * 2^20), kind) break end
          got = got + #data
        end
        assert(got == 32 * 2^20, got)
        "#,
    );
}

#[test]
fn the_server_closes() {
    let server = talks(|request, ws| {
        let frame = (!request.line.ends_with("/bare")).then(|| CloseFrame {
            code: 1001.into(),
            reason: "restart".into(),
        });
        ws.send(Message::text("last")).unwrap();
        ws.close(frame).unwrap();
        // The client answers with the same code.
        let expected = if request.line.ends_with("/bare") {
            1005
        } else {
            1001
        };
        assert_eq!(hear_close(ws), Ok(expected));
    });
    let t = test(&server);
    t.start("connect(url)");
    t.wait_until("ended");
    assert_eq!(log(&t), ["open nil", "text last", "close 1001 restart"]);
    t.start("log, ended = {}, false connect(url .. '/bare')");
    t.wait_until("ended");
    assert_eq!(log(&t), ["open nil", "text last", "close 1005 "]);
    t.start("ok, err = ws:send('x') ws:close()");
    t.run("assert(ok == nil and err.code == 'ENOTCONN') assert(#log == 3)");
    no_tasks(&t);
}

#[test]
fn we_close_after_what_was_sent_and_hear_nothing_more() {
    let codes = Arc::new(Mutex::new(Vec::new()));
    let heard = codes.clone();
    let server = talks(move |_, ws| {
        ws.send(Message::text("first")).unwrap();
        let mut n = 0;
        while let Ok(message) = ws.read() {
            match message {
                Message::Text(_) => {
                    n += 1;
                    let _ = ws.send(Message::text("late"));
                }
                Message::Close(frame) => heard.lock().unwrap().push((n, frame.unwrap())),
                _ => {}
            }
        }
    });
    let t = test(&server);
    t.start(
        r#"
        connect(url, { on_message = function(data)
          log[#log + 1] = data
          for i = 1, 100 do ws:send("m") end
          ws:close(1000, "thanks")
          local ok, err = ws:send("x")
          assert(not ok and err.code == "ENOTCONN")
        end })
        "#,
    );
    t.wait_until("ended");
    assert_eq!(log(&t), ["open nil", "first", "close 1000 thanks"]);
    let codes = codes.lock().unwrap();
    assert_eq!(codes.len(), 1);
    assert_eq!((codes[0].0, &*codes[0].1.reason), (100, "thanks"));
    no_tasks(&t);
}

#[test]
fn a_server_that_ignores_the_close_is_left() {
    let gone = Arc::new(AtomicUsize::new(0));
    let count = gone.clone();
    let server = talks(move |_, ws| {
        while ws.get_mut().read(&mut [0; 100]).is_ok_and(|n| n > 0) {}
        count.fetch_add(1, Ordering::SeqCst);
    });
    let t = test(&server);
    t.start("connect(url)");
    t.wait_until("#log == 1");
    let start = Instant::now();
    t.start("ws:close(4000)");
    t.wait_until("ended");
    assert!(start.elapsed() >= Duration::from_millis(2900));
    assert_eq!(log(&t), ["open nil", "close 1006 "]);
    wait_for("closed socket", || gone.load(Ordering::SeqCst) == 1);
    no_tasks(&t);
}

#[test]
fn a_lost_connection_is_an_error_after_the_messages() {
    let server = talks(|_, ws| ws.send(Message::text("last")).unwrap());
    let t = test(&server);
    t.start("connect(url)");
    t.wait_until("ended");
    assert_eq!(log(&t), ["open nil", "text last", "error ECONNRESET"]);
    t.run(
        r#"
        assert(tostring(failure):find("the connection to 127.0.0.1 was lost", 1, true))
        local ws = assert(gpui.ws.connect(url))
        assert(ws:receive() == "last")
        local data, err = ws:receive()
        assert(data == nil and err.code == "ECONNRESET", tostring(err))
        "#,
    );
    // Without anybody to tell, it is printed.
    t.start("gpui.ws.connect(url, { on_message = function() end })");
    wait_for("report", || {
        t.cx.run_until_parked();
        take_reported().iter().any(|e| e.contains("was lost"))
    });
    no_tasks(&t);
}

#[test]
fn failures_to_connect_are_error_tables() {
    let server = Server::new(|request, stream| match &request.line[..] {
        "GET /garbage" => {
            let _ = stream.write_all(b"this is not HTTP\r\n\r\n");
        }
        "GET /slow" => {
            let _ = stream.read(&mut [0]);
        }
        "GET /403" => {
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 2\r\n\r\nno");
        }
        "GET /key" => {
            let _ = stream.write_all(
                b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\n\
                  Upgrade: websocket\r\nSec-WebSocket-Accept: wrong\r\n\r\n",
            );
        }
        "GET /protocol" => drop(upgrade(request, stream, "")),
        _ => {}
    });
    let t = test(&server);
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    t.rt.lua().globals().set("free", port).unwrap();
    t.run(
        r#"
        local function fails(url, opts, code, message)
          local ws, err = gpui.ws.connect(url, opts)
          assert(ws == nil, url)
          assert(err.code == code, url .. ": " .. tostring(err))
          assert(err.message:find(message, 1, true), err.message)
          return err
        end
        fails("ws://127.0.0.1:" .. free, nil, "ECONNREFUSED", "127.0.0.1 refused the connection")
        fails("ws://" .. ("a"):rep(70) .. ".invalid/", nil, "ENOTFOUND", "unknown host: aaa")
        fails(url .. "/garbage", nil, "EPROTO", "opened no WebSocket")
        fails(url .. "/key", nil, "EPROTO", "opened no WebSocket")
        fails(url .. "/protocol", { protocols = { "a" } }, "EPROTO", "opened no WebSocket")
        fails(url .. "/nothing", nil, "ECONNRESET", "was lost")
        fails(url .. "/slow", { timeout = 50 }, "ETIMEDOUT", "no connection to 127.0.0.1 within 50 ms")
        assert(fails(url .. "/403", nil, "ESTATUS", "403 Forbidden").status == 403)
        "#,
    );
    // With callbacks, `on_error` is the only one.
    t.start("connect(url .. '/403')");
    t.wait_until("ended");
    assert_eq!(log(&t), ["error ESTATUS"]);
    assert_eq!(t.eval::<String>("ws:state()"), "closed");
    no_tasks(&t);
}

#[test]
fn what_breaks_the_protocol_closes_with_the_right_code() {
    let codes = Arc::new(Mutex::new(Vec::new()));
    let heard = codes.clone();
    let server = talks(move |request, ws| {
        let frame: &[u8] = match &request.line[..] {
            "GET /utf8" => b"\x81\x02\xff\xfe",
            "GET /masked" => b"\x81\x81\0\0\0\0a",
            "GET /reserved" => b"\xc1\x01a",
            // Says that 101 bytes follow. They don't need to.
            "GET /large" => b"\x82\x65",
            // Two fragments of 60 bytes, each small enough.
            _ => &[&[0x02, 60][..], &[0; 60], &[0x80, 60], &[0; 60]].concat(),
        };
        ws.send(Message::binary(vec![1; 100])).unwrap();
        ws.get_mut().write_all(frame).unwrap();
        heard.lock().unwrap().push(hear_close(ws));
    });
    let t = test(&server);
    for (path, error, code) in [
        ("utf8", "EPROTO", 1007),
        ("masked", "EPROTO", 1002),
        ("reserved", "EPROTO", 1002),
        ("large", "EFBIG", 1009),
        ("parts", "EFBIG", 1009),
    ] {
        t.start(&format!(
            "log, ended = {{}}, false connect(url .. '/{path}', {{ max_bytes = 100 }})"
        ));
        t.wait_until("ended");
        let log = log(&t);
        assert_eq!(log.len(), 3, "{path}: {log:?}");
        assert_eq!(log[2], format!("error {error}"), "{path}");
        wait_for("code", || !codes.lock().unwrap().is_empty());
        assert_eq!(codes.lock().unwrap().pop(), Some(Ok(code)), "{path}");
    }
    no_tasks(&t);
}

#[test]
fn pings_are_answered_without_lua() {
    let (tx, rx) = mpsc::channel();
    let tx = Mutex::new(tx);
    let server = talks(move |_, ws| {
        ws.send(Message::Ping("are you there".into())).unwrap();
        let _ = tx.lock().unwrap().send(ws.read().unwrap());
    });
    let t = test(&server);
    t.start("connect(url)");
    // The main thread does nothing meanwhile.
    let pong = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(pong, Message::Pong("are you there".into()));
}

#[test]
fn send_returns_an_error_when_it_can_not() {
    let (tx, rx) = mpsc::channel::<()>();
    let rx = Mutex::new(rx);
    let server = talks(move |_, ws| {
        // Doesn't read until it is told to.
        let _ = rx.lock().unwrap().recv();
        echo(ws);
    });
    let t = test(&server);
    t.start(
        r#"
        connect(url, { on_message = function(data) got = (got or 0) + 1 return false end })
        ok, err = ws:send("early")
        assert(ok == nil and err.code == "ENOTCONN" and err.message:find("isn't open yet"))
        "#,
    );
    t.wait_until("#log == 1");
    t.start(
        r#"
        ok, err = ws:send(("x"):rep(16 * 2^20))
        assert(ok == nil and err.code == "EFBIG", tostring(err))
        sent = 0
        repeat
          ok, err = ws:send(("x"):rep(2^20))
          sent = sent + (ok and 1 or 0)
        until not ok
        assert(err.code == "EAGAIN", tostring(err))
        assert(sent >= 15 and sent < 40, sent)
        assert(ws:buffered() > 15 * 2^20)
        "#,
    );
    tx.send(()).unwrap();
    t.wait_until("got == sent");
    t.start("assert(ws:send('again') and ws:buffered() < 2^20)");
    t.wait_until("got == sent + 1");
}

#[test]
fn closing_while_connecting_ends_it_at_once() {
    let closed = Arc::new(AtomicUsize::new(0));
    let count = closed.clone();
    // Never answers.
    let server = Server::new(move |_, stream| {
        let _ = stream.read(&mut [0]);
        count.fetch_add(1, Ordering::SeqCst);
    });
    let t = test(&server);
    t.start("connect(url)");
    wait_for("request", || server.seen().len() == 1);
    let start = Instant::now();
    t.start("ws:close() assert(ws:state() == 'closing')");
    // Without waiting for the thread.
    assert_eq!(log(&t), ["close 1006 "]);
    assert_eq!(t.eval::<String>("ws:state()"), "closed");
    wait_for("closed connection", || closed.load(Ordering::SeqCst) == 1);
    assert!(start.elapsed() < Duration::from_secs(1));
    // Closed before it begins: no connection at all.
    t.start("log = {} connect(url):close()");
    assert_eq!(log(&t), ["close 1006 "]);
    no_tasks(&t);
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn connections_end_with_their_component() {
    let codes = Arc::new(Mutex::new(Vec::new()));
    let heard = codes.clone();
    let server = talks(move |_, ws| {
        ws.send(Message::text("hi")).unwrap();
        let code = hear_close(ws);
        heard.lock().unwrap().push(code);
    });
    let t = test(&server);
    t.start(
        r#"
        renders, app_renders, calls = 0, 0, 0
        local C = gpui.component({
          mount = function(self)
            self:async(function()
              local ws = assert(gpui.ws.connect(url))
              self.first = ws:receive()
              ws:receive()
              resumed = true
            end)
            local function called() calls = calls + 1 end
            other = self:connect(url, {
              on_message = function(data) self.second = data end,
              on_close = called, on_error = called,
            })
            self:on_cleanup(function() late = self:connect(url, { on_close = called }) end)
          end,
          render = function(self)
            renders = renders + 1
            seen = tostring(self.first) .. tostring(self.second)
            return seen
          end,
        })
        shown = true
        win = gpui.api.open_window({ render = function()
          app_renders = app_renders + 1
          return shown and C() or "gone"
        end })
        "#,
    );
    t.wait_until("seen == 'hihi'");
    // Only the component was re-rendered for them.
    t.start("assert(app_renders == 1 and renders > 1, app_renders)");
    t.start("shown = false gpui.api.notify(win)");
    wait_for("closes", || codes.lock().unwrap().len() == 2);
    assert_eq!(*codes.lock().unwrap(), [Ok(1001), Ok(1001)]);
    no_tasks(&t);
    t.start("assert(calls == 0 and not resumed and other:state() == 'closed')");
    // The one made too late never began.
    t.start("assert(late:state() == 'closed')");
    assert_eq!(server.seen().len(), 2);
}

#[test]
fn a_component_that_goes_away_stops_connecting() {
    let closed = Arc::new(AtomicUsize::new(0));
    let count = closed.clone();
    let server = Server::new(move |_, stream| {
        let _ = stream.read(&mut [0]);
        count.fetch_add(1, Ordering::SeqCst);
    });
    let t = test(&server);
    t.start(
        r#"
        local C = gpui.component({
          mount = function(self)
            self:async(function() gpui.ws.connect(url) resumed = true end)
          end,
          render = function() return "x" end,
        })
        shown = true
        win = gpui.api.open_window({ render = function() return shown and C() or "gone" end })
        "#,
    );
    wait_for("request", || server.seen().len() == 1);
    t.start("shown = false gpui.api.notify(win)");
    wait_for("closed connection", || closed.load(Ordering::SeqCst) == 1);
    no_tasks(&t);
    assert!(!t.eval::<bool>("resumed or false"));
}

#[test]
fn quitting_the_app_closes_connections_without_a_callback() {
    let codes = Arc::new(Mutex::new(Vec::new()));
    let heard = codes.clone();
    let server = talks(move |_, ws| {
        let code = hear_close(ws);
        heard.lock().unwrap().push(code);
    });
    let t = test(&server);
    t.start("connect(url)");
    t.wait_until("#log == 1");
    let started = Instant::now();
    t.cx.quit();
    t.cx.run_until_parked();
    assert!(started.elapsed() < Duration::from_secs(1));
    wait_for("close", || !codes.lock().unwrap().is_empty());
    assert_eq!(*codes.lock().unwrap(), [Ok(1001)]);
    assert_eq!(log(&t), ["open nil"]);
}

#[test]
fn a_connection_outlives_a_reload() {
    let server = talks(|_, ws| echo(ws));
    let t = test(&server);
    let dir = TempDir::new("ws-reload");
    let src = r#"
        loads = (loads or 0) + 1
        gpui.g.ws = gpui.g.ws or connect(url)
        win = gpui.api.open_window({ render = function() return "x" end })
    "#;
    let file = dir.write("init.lua", src);
    t.cx.update(|cx| t.rt.exec_file(&file, cx)).unwrap();
    t.wait_until("#log == 1");
    t.start("gpui.api.reload()");
    t.wait_until("loads == 2");
    t.start("assert(gpui.g.ws:send('still here'))");
    t.wait_until("#log == 2");
    assert_eq!(log(&t), ["open nil", "text still here"]);
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn a_burst_is_delivered_in_batches() {
    let (tx, rx) = mpsc::channel::<()>();
    let tx = Mutex::new(tx);
    let server = talks(move |_, ws| {
        for i in 1..=20_000 {
            ws.write(Message::text(i.to_string())).unwrap();
        }
        ws.flush().unwrap();
        let _ = tx.lock().unwrap().send(());
        let _ = hear_close(ws);
    });
    let t = test(&server);
    t.start(
        r#"
        renders, count = 0, 0
        gpui.api.open_window({ render = function() renders = renders + 1 return tostring(count) end })
        connect(url, { on_message = function(data)
          count = count + 1
          if data ~= tostring(count) then wrong = true end
        end })
        "#,
    );
    // They all arrive while the window is busy.
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    t.wait_until("count == 20000");
    let renders = t.eval::<u32>("renders");
    assert!(renders < 400, "{renders} renders");
    assert!(!t.eval::<bool>("wrong or false"));
    // `false` means that nothing changed.
    let server = talks(|_, ws| echo(ws));
    let t = test(&server);
    t.start(
        r#"
        renders = 0
        gpui.api.open_window({ render = function() renders = renders + 1 return "x" end })
        connect(url, {
          on_open = function() return false end,
          on_message = function() got = true return false end,
        })
        "#,
    );
    t.wait_until("ws:state() == 'open'");
    t.start("ws:send('x')");
    t.wait_until("got");
    assert_eq!(t.eval::<u32>("renders"), 1);
}

#[test]
fn a_slow_app_makes_the_server_wait() {
    const TOTAL: usize = 1000;
    let sent = Arc::new(AtomicUsize::new(0));
    let count = sent.clone();
    let server = talks(move |_, ws| {
        for _ in 0..TOTAL {
            if ws.send(Message::binary(vec![0; 65536])).is_err() {
                return;
            }
            count.fetch_add(1, Ordering::SeqCst);
        }
        let _ = hear_close(ws);
    });
    let t = test(&server);
    // Nobody receives.
    t.start("connect(url, { on_message = false })");
    t.wait_until("#log == 1");
    let mut before = 0;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        let now = sent.load(Ordering::SeqCst);
        if now == before {
            break;
        }
        before = now;
    }
    // 4 MiB for us, and what the system keeps.
    assert!((60..500).contains(&before), "{before} of {TOTAL} were sent");
    t.run(&format!(
        "for i = 1, {TOTAL} do assert(#ws:receive() == 65536) end"
    ));
    // The server also hears that we close while it waits.
    t.start("ws:close() connect(url, { on_message = false })");
    t.wait_until("ended");
    t.start("ended = false");
    t.wait_until("ws:state() == 'open'");
    std::thread::sleep(Duration::from_millis(50));
    t.start("ws:close()");
    t.wait_until("ended");
    no_tasks(&t);
}

#[test]
fn wrong_arguments_raise_errors_at_the_callers_line() {
    let server = talks(|_, ws| echo(ws));
    let t = test(&server);
    t.start("connect(url)");
    t.wait_until("#log == 1");
    for (call, message) in [
        ("gpui.ws.connect(nil, cb)", "url must be a string, got nil"),
        (
            "gpui.ws.connect('example', cb)",
            "url 'example': relative URL",
        ),
        (
            "gpui.ws.connect(base, cb)",
            "only ws and wss addresses work",
        ),
        (
            "gpui.ws.connect(url, { on_open = 1 })",
            "opts.on_open must be a function",
        ),
        ("with({ nope = 1 })", "unknown option 'nope'"),
        ("with({ timeout = 0 })", "opts.timeout must be at least 1"),
        (
            "with({ max_bytes = 'x' })",
            "opts.max_bytes must be a non-negative number",
        ),
        (
            "with({ protocols = 'a' })",
            "opts.protocols must be a list of strings",
        ),
        (
            "with({ protocols = { 'a, b' } })",
            "opts.protocols: invalid name 'a, b'",
        ),
        (
            "with({ protocols = { 'a\\r\\nb: c' } })",
            "opts.protocols: invalid name",
        ),
        (
            "with({ headers = { a = 'x\\r\\nb: y' } })",
            "headers['a'] has a line break",
        ),
        (
            "with({ headers = { Upgrade = 'x' } })",
            "'upgrade' is set by LuaGPUI",
        ),
        (
            "with({ headers = { ['Sec-WebSocket-Protocol'] = 'x' } })",
            "is set by LuaGPUI; use opts.protocols",
        ),
        ("gpui.ws.connect(url)", "pass a callback such as on_message"),
        ("ws:send()", "send: data must be a string, got nil"),
        (
            "ws:send('x', { binary = 1 })",
            "opts.binary must be a boolean",
        ),
        ("ws:send('x', { nope = 1 })", "unknown option 'nope'"),
        ("ws.send('x')", "use a colon: ws:send(...)"),
        ("ws:close(1005)", "code 1005 can't be sent"),
        ("ws:close(1000.5)", "code 1000.5 can't be sent"),
        ("ws:close(1000, ('x'):rep(124))", "only 123 fit"),
        ("ws:receive()", "the connection has an on_message"),
    ] {
        // Tail calls would hide the line.
        let error = t.raises(&format!(
            "cb = {{ on_open = print }} \
             function with(opts) opts.on_open = print local ws = gpui.ws.connect(url, opts) return ws end \
             \n{call} x = 1"
        ));
        let line = if call.starts_with("with") { 1 } else { 2 };
        let place = format!("user.lua:{line}: gpui.ws");
        assert!(error.contains(&place), "{call}: {error}");
        assert!(error.contains(message), "{call}: {error}");
    }
    // Text that isn't UTF-8 is repaired, as everywhere.
    t.start("ws:send('a\\255')");
    t.wait_until("log[#log] == 'text a\u{fffd}'");
    t.start("plain = connect(url, { on_message = false })");
    let error = t.raises("\nplain:receive() x = 1");
    assert!(
        error.contains("user.lua:2: gpui.ws: receive: must be called inside"),
        "{error}"
    );
}

#[test]
fn the_example_talks_to_a_server() {
    let server = talks(|_, ws| echo(ws));
    let t = test(&server);
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/websocket.lua");
    let src = std::fs::read_to_string(file).unwrap();
    let src = src.replace(":9001", &format!(":{}", server.port));
    t.start(&format!(
        "{src}\n example = {{ connect = connect, send = send, state = state, lines = lines, win = win }}"
    ));
    t.start("example.connect()");
    t.wait_until("example.state() == 'open'");
    t.start("gpui.api.set_value(example.win, 'draft', 'hello')");
    t.start("example.send()");
    t.wait_until("example.lines[4]");
    t.run(
        r#"
        assert(example.lines[3].who == "me" and example.lines[3].text == "hello")
        assert(example.lines[4].who == "server" and example.lines[4].text == "hello")
        "#,
    );
}

// ---------------------------------------------------------------------------
// The client alone
// ---------------------------------------------------------------------------

fn request(url: &str) -> Request {
    Request {
        url: parse_ws_url(url).unwrap(),
        headers: Default::default(),
        timeout: Duration::from_secs(10),
        max_bytes: 1 << 20,
        proxies: Proxies::default(),
        tls: None,
    }
}

fn wait_end(link: &Link) -> End {
    let start = Instant::now();
    loop {
        if let Some(end) = link.take_end() {
            return end;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no end");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn wait_message(link: &Link) -> Message {
    let start = Instant::now();
    loop {
        if let Some(message) = link.pop() {
            return message;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no message");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn failure(end: End) -> crate::http_client::Failure {
    match end {
        End::Failed(failure, _) => failure,
        End::Closed { code, .. } => panic!("closed with {code}"),
    }
}

#[test]
fn a_connection_goes_through_the_proxy() {
    let proxy = Server::new(|request, stream| {
        assert_eq!(request.line, "CONNECT example.invalid:80");
        // user:p@ss
        let auth = request.header("proxy-authorization");
        assert_eq!(auth.as_deref(), Some("Basic dXNlcjpwQHNz"));
        let _ = stream.write_all(b"HTTP/1.1 200 Connected\r\nX: y\r\n\r\n");
        let mut inner = std::io::BufReader::new(stream.try_clone().unwrap());
        let request = Seen::read(&mut inner).unwrap();
        assert_eq!(request.header("host").as_deref(), Some("example.invalid"));
        echo(&mut upgrade(&request, stream.try_clone().unwrap(), ""));
    });
    let through = |proxy: String| Request {
        proxies: Proxies {
            http: Some(proxy),
            ..Default::default()
        },
        ..request("ws://example.invalid/x")
    };
    let link = Link::default();
    let address = format!("http://user:p%40ss@127.0.0.1:{}", proxy.port);
    start(through(address), link.clone());
    assert!(link.send(Message::text("through")).is_ok());
    assert_eq!(wait_message(&link), Message::text("through"));
    link.close(1000, "");
    assert!(matches!(wait_end(&link), End::Closed { code: 1000, .. }));

    let refuses = Server::fixed("403 Forbidden", "", b"");
    for (proxy, message) in [
        (
            format!("http://127.0.0.1:{}", refuses.port),
            "403 Forbidden",
        ),
        (
            "socks5://127.0.0.1:1".into(),
            "only through http:// proxies",
        ),
        ("https://127.0.0.1:1".into(), "only through http:// proxies"),
    ] {
        let link = Link::default();
        start(through(proxy), link.clone());
        let failure = failure(wait_end(&link));
        assert_eq!(failure.code, "EPROXY", "{failure}");
        assert!(failure.message.contains(message), "{failure}");
    }
}

#[test]
fn wss_uses_the_proxy_for_https() {
    let proxies = Proxies {
        https: Some("http://127.0.0.1:1".into()),
        ..Default::default()
    };
    let chosen = |url: &str| proxies.choose(&parse_ws_url(url).unwrap()).unwrap();
    assert!(chosen("wss://example.invalid").is_some());
    assert!(chosen("ws://example.invalid").is_none());
    assert!(chosen("wss://localhost").is_none());
}

/// A server with the self-signed certificate of `testdata`.
fn tls_server(
    talk: impl Fn(&mut WebSocket<rustls::StreamOwned<rustls::ServerConnection, TcpStream>>)
    + Send
    + 'static,
) -> u16 {
    use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
    let cert = CertificateDer::from(&include_bytes!("testdata/self-signed.cert.der")[..]);
    let key = PrivatePkcs8KeyDer::from(&include_bytes!("testdata/self-signed.key.der")[..]);
    let config = rustls::ServerConfig::builder_with_provider(crate::http_client::crypto())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key.into())
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let connection = rustls::ServerConnection::new(config.clone()).unwrap();
            let stream = rustls::StreamOwned::new(connection, stream.unwrap());
            if let Ok(mut ws) = tungstenite::accept(stream) {
                talk(&mut ws);
            }
        }
    });
    port
}

#[test]
fn a_certificate_that_the_system_does_not_trust_is_refused() {
    let port = tls_server(|_| panic!("a connection"));
    let link = Link::default();
    let mut request = request(&format!("wss://localhost:{port}"));
    let secret = "secret".parse().unwrap();
    request.headers.insert("authorization", secret);
    start(request, link.clone());
    let failure = failure(wait_end(&link));
    assert_eq!(failure.code, "ETLS", "{failure}");
    assert!(failure.message.contains("certificate"), "{failure}");
}

#[test]
fn a_secure_connection_reads_while_it_can_not_write() {
    use rustls::pki_types::CertificateDer;
    let port = tls_server(|ws| {
        let got = stubborn(ws, 16 << 20);
        ws.send(Message::text(got.to_string())).unwrap();
        while ws.read().is_ok() {}
    });
    let mut roots = rustls::RootCertStore::empty();
    let cert = &include_bytes!("testdata/self-signed.cert.der")[..];
    roots.add(CertificateDer::from(cert)).unwrap();
    let config = rustls::ClientConfig::builder_with_provider(crate::http_client::crypto())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let link = Link::default();
    let request = Request {
        tls: Some(Arc::new(config)),
        ..request(&format!("wss://localhost:{port}"))
    };
    start(request, link.clone());
    for _ in 0..8 {
        assert!(link.send(Message::binary(vec![1; 1 << 20])).is_ok());
    }
    let mut got = 0;
    let last = loop {
        match wait_message(&link) {
            Message::Binary(data) => got += data.len(),
            other => break other,
        }
    };
    assert_eq!(got, 16 << 20);
    assert_eq!(last, Message::text((8 << 20).to_string()));
    link.close(1000, "");
    assert!(matches!(wait_end(&link), End::Closed { code: 1000, .. }));
}
