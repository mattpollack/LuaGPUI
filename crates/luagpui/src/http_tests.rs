//! `gpui.http` and web images, against a server on 127.0.0.1 that the test
//! starts itself. Nothing here talks to another computer.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::TestAppContext;

use crate::async_api::task_count;
use crate::host_tests::TempDir;
use crate::http_client::{Proxies, parse_url};
use crate::runtime::{Runtime, take_reported};

/// What the server got.
#[derive(Clone, Debug, Default)]
pub(crate) struct Seen {
    /// `GET /path`
    pub line: String,
    /// Names in lower case.
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Seen {
    pub fn read(stream: &mut BufReader<TcpStream>) -> Option<Self> {
        let mut line = String::new();
        stream.read_line(&mut line).ok()?;
        let mut seen = Self {
            line: line.trim_end().strip_suffix(" HTTP/1.1")?.into(),
            ..Self::default()
        };
        loop {
            let mut line = String::new();
            stream.read_line(&mut line).ok()?;
            let Some((name, value)) = line.trim_end().split_once(": ") else {
                break;
            };
            seen.headers.push((name.to_lowercase(), value.into()));
        }
        let len = seen.header("content-length").map(|n| n.parse().unwrap());
        seen.body = vec![0; len.unwrap_or(0)];
        stream.read_exact(&mut seen.body).ok()?;
        Some(seen)
    }

    pub fn header(&self, name: &str) -> Option<String> {
        let mut headers = self.headers.iter();
        headers.find(|(n, _)| n == name).map(|(_, v)| v.clone())
    }

    fn path(&self) -> &str {
        self.line.split_once(' ').unwrap().1
    }
}

pub(crate) struct Server {
    pub port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Server {
    /// `answer` writes the whole response; then the connection is closed.
    pub fn new(answer: impl Fn(&Seen, &mut TcpStream) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::<Mutex<Vec<Seen>>>::default();
        let (log, answer) = (seen.clone(), Arc::new(answer));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (log, answer) = (log.clone(), answer.clone());
                std::thread::spawn(move || {
                    let mut stream = BufReader::new(stream.unwrap());
                    if let Some(request) = Seen::read(&mut stream) {
                        log.lock().unwrap().push(request.clone());
                        answer(&request, stream.get_mut());
                    }
                });
            }
        });
        Self { port, seen }
    }

    /// Answers every request the same.
    pub fn fixed(status: &'static str, headers: &'static str, body: &[u8]) -> Self {
        let body = body.to_vec();
        Self::new(move |_, stream| respond(stream, status, headers, &body))
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }
}

/// `headers`: lines that end with `\r\n`.
fn respond(stream: &mut TcpStream, status: &str, headers: &str, body: &[u8]) {
    let len = body.len();
    let head = format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {len}\r\n\r\n");
    // Fails if the client has gone, which some tests want.
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

pub(crate) struct Test {
    pub cx: TestAppContext,
    pub rt: Runtime,
}

impl Test {
    /// `base` is the address of the server in Lua.
    pub fn new(server: &Server) -> Self {
        let cx = TestAppContext::single();
        let rt = Runtime::new(None).unwrap();
        take_reported();
        let globals = rt.lua().globals();
        let base = format!("http://127.0.0.1:{}", server.port);
        globals.set("base", base).unwrap();
        let setup = r#"
            request = gpui.http.request
            function finish(...) result = { n = select('#', ...), ... } done = true end
        "#;
        rt.lua().load(setup).exec().unwrap();
        Self { cx, rt }
    }

    pub fn start(&self, src: &str) {
        self.cx
            .update(|cx| self.rt.exec_lua(src, cx))
            .unwrap_or_else(|e| panic!("{e}"));
        self.cx.run_until_parked();
    }

    pub fn eval<T: mlua::FromLuaMulti>(&self, expr: &str) -> T {
        let chunk = self.rt.lua().load(format!("return {expr}"));
        chunk.eval().unwrap()
    }

    pub fn wait_until(&self, condition: &str) {
        let start = Instant::now();
        while !self.eval::<bool>(&format!("not not ({condition})")) {
            assert!(start.elapsed() < Duration::from_secs(10), "no {condition}");
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// Runs `body` in a coroutine until it returns; its asserts are the test.
    pub fn run(&self, body: &str) {
        self.start(&format!(
            "done = false gpui.async.run(function() {body}\n done = true end)"
        ));
        let start = Instant::now();
        while !self.eval::<bool>("done") {
            assert_eq!(take_reported(), Vec::<String>::new());
            assert!(start.elapsed() < Duration::from_secs(10), "never done");
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(take_reported(), Vec::<String>::new());
    }

    /// The error that `src` raises.
    pub fn raises(&self, src: &str) -> String {
        let chunk = self.rt.lua().load(src).set_name("=user.lua");
        chunk.exec().unwrap_err().to_string()
    }
}

#[test]
fn a_request_and_its_response_as_lua_sees_them() {
    let server = Server::fixed(
        "201 Created",
        "X-Thing: a\r\nX-Thing: b\r\nSet-Cookie: x=1\r\nSet-Cookie: y=2\r\n",
        b"\0\xffbytes",
    );
    let t = Test::new(&server);
    t.run(
        r#"
        local res, err = request(base .. "/a?q=1#part", {
          method = "put",
          headers = { ["X-Token"] = "secret", Accept = "text/plain", ["X-List"] = { "1", "2" } },
          body = "\0\254data",
        })
        assert(not err, tostring(err))
        assert(res.status == 201 and res.ok)
        assert(res.body == "\0\255bytes")
        assert(res.url == base .. "/a?q=1")
        assert(res.headers["x-thing"] == "a, b" and res.headers["X-Thing"] == "a, b")
        assert(res.headers["set-cookie"] == "x=1\ny=2")
        assert(res.headers.missing == nil)
        "#,
    );
    let seen = &server.seen()[0];
    assert_eq!(seen.line, "PUT /a?q=1");
    assert_eq!(seen.body, b"\0\xfedata");
    assert_eq!(seen.header("x-token").unwrap(), "secret");
    assert_eq!(seen.header("accept").unwrap(), "text/plain");
    let list = seen.headers.iter().filter(|(name, _)| name == "x-list");
    assert_eq!(list.count(), 2);
}

#[test]
fn nothing_identifying_is_sent_and_no_cookie_is_kept() {
    let server = Server::fixed("200 OK", "Set-Cookie: id=1; Path=/\r\n", b"");
    let t = Test::new(&server);
    t.run(
        r#"
        request(base)
        gpui.http.set_user_agent("myapp/2")
        request(base)
        request(base, { headers = { ["User-Agent"] = "other" } })
        gpui.http.set_user_agent("")
        request(base)
        gpui.http.set_user_agent()
        request(base)
        "#,
    );
    let seen = server.seen();
    let names: Vec<_> = seen[0].headers.iter().map(|(name, _)| &name[..]).collect();
    let mut names = names;
    names.sort_unstable();
    assert_eq!(names, ["accept", "accept-encoding", "host", "user-agent"]);
    let default = concat!("luagpui/", env!("CARGO_PKG_VERSION"));
    let agents: Vec<_> = seen.iter().map(|s| s.header("user-agent")).collect();
    let expected = [
        Some(default),
        Some("myapp/2"),
        Some("other"),
        None,
        Some(default),
    ];
    assert_eq!(agents, expected.map(|name| name.map(str::to_string)));
}

#[test]
fn methods_and_bodies() {
    let server = Server::fixed("200 OK", "", b"hello");
    let t = Test::new(&server);
    t.run(
        r#"
        assert(request(base).body == "hello")
        assert(request(base, { body = "x" }).body == "hello")
        assert(request(base, { method = "GET", body = "x" }).body == "hello")
        assert(request(base, { method = "POST" }).body == "hello")
        assert(request(base, { method = "DELETE" }).body == "hello")
        assert(request(base, { method = "PROPFIND" }).body == "hello")
        local head = request(base, { method = "HEAD" })
        assert(head.body == "" and head.headers["content-length"] == "5")
        "#,
    );
    let seen: Vec<_> = server
        .seen()
        .iter()
        .map(|s| {
            let method = s.line.split(' ').next().unwrap().to_string();
            (method, s.header("content-length"))
        })
        .collect();
    let expected = [
        ("GET", None),
        ("POST", Some("1")),
        ("GET", Some("1")),
        ("POST", Some("0")),
        ("DELETE", None),
        ("PROPFIND", None),
        ("HEAD", None),
    ];
    assert_eq!(
        seen,
        expected.map(|(method, len)| (method.to_string(), len.map(str::to_string)))
    );
}

#[test]
fn a_callback_gets_the_response_and_the_error_first() {
    let server = Server::fixed("404 Not Found", "", b"no such page");
    let t = Test::new(&server);
    t.start("handle = request(base, function(...) finish(...) return false end)");
    t.wait_until("done");
    // A status is not an error.
    t.run(
        r#"
        local err, res = result[1], result[2]
        assert(err == nil and res.status == 404 and not res.ok and res.body == "no such page")
        handle:cancel() -- too late, and harmless
        "#,
    );
    assert_eq!(task_count(t.rt.lua()), 0);
}

#[test]
fn compressed_responses_are_unpacked_and_limited() {
    // `printf 'aaaa…' | gzip`, of 100,000 bytes: made here, so that the size
    // that counts is clearly the unpacked one.
    let stored = {
        // One stored block per 60,000 bytes.
        let data = vec![b'a'; 100_000];
        let mut out = b"\x1f\x8b\x08\0\0\0\0\0\0\x03".to_vec();
        let mut blocks = data.chunks(60_000).peekable();
        while let Some(block) = blocks.next() {
            let len = block.len() as u16;
            out.push(blocks.peek().is_none() as u8);
            out.extend(len.to_le_bytes());
            out.extend((!len).to_le_bytes());
            out.extend(block);
        }
        let crc = data.iter().fold(!0u32, |crc, byte| {
            (0..8).fold(crc ^ *byte as u32, |c, _| {
                (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())
            })
        });
        out.extend((!crc).to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out
    };
    let server = Server::fixed("200 OK", "Content-Encoding: gzip\r\n", &stored);
    let t = Test::new(&server);
    t.run(
        r#"
        local res = assert(request(base))
        assert(res.body == ("a"):rep(100000), #res.body)
        local none, err = request(base, { max_bytes = 99999 })
        assert(not none and err.code == "EFBIG", tostring(err))
        "#,
    );
}

#[test]
fn a_response_over_the_limit_is_an_error() {
    let server = Server::new(|request, stream| match request.path() {
        "/known" => respond(stream, "200 OK", "", &[b'x'; 101]),
        _ => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
            let _ = stream.write_all(&[b'x'; 101]);
        }
    });
    let t = Test::new(&server);
    t.run(
        r#"
        for _, path in ipairs({ "/known", "/unknown" }) do
          local res, err = request(base .. path, { max_bytes = 100 })
          assert(res == nil and err.code == "EFBIG", tostring(err))
          assert(tostring(err):find("larger than the limit of 100 bytes", 1, true))
          assert(#request(base .. path, { max_bytes = 101 }).body == 101)
        end
        "#,
    );
}

#[test]
fn redirects() {
    let other = Server::fixed("200 OK", "", b"other");
    let port = other.port;
    let server = Server::new(move |request, stream| {
        let to = |stream: &mut TcpStream, status, target: &str| {
            respond(stream, status, &format!("Location: {target}\r\n"), b"moved");
        };
        match request.path() {
            "/301" => to(stream, "301 Moved", "/end"),
            "/303" => to(stream, "303 See Other", "end?x=1"),
            "/307" => to(stream, "307 Temporary Redirect", "/end"),
            "/other" => to(stream, "302 Found", &format!("http://127.0.0.1:{port}/")),
            "/loop" => to(stream, "302 Found", "/loop"),
            "/file" => to(stream, "302 Found", "file:///etc/passwd"),
            "/bare" => respond(stream, "302 Found", "", b"bare"),
            _ => respond(stream, "200 OK", "", b"end"),
        }
    });
    let t = Test::new(&server);
    t.run(
        r#"
        local headers = { Authorization = "a", Cookie = "c", ["Content-Type"] = "text/plain" }
        local function post(path, opts)
          opts = opts or {}
          opts.body, opts.headers = "data", headers
          return request(base .. path, opts)
        end
        assert(post("/301").url == base .. "/end")
        assert(post("/303").url == base .. "/end?x=1")
        assert(post("/307").body == "end")
        assert(post("/other").body == "other")

        local res = post("/301", { redirects = 0 })
        assert(res.status == 301 and res.headers.location == "/end" and res.body == "moved")
        assert(post("/bare").body == "bare")

        local none, err = post("/loop", { redirects = 3 })
        assert(not none and err.code == "EREDIRECT" and err.message == "more than 3 redirects")
        none, err = post("/file")
        assert(not none and err.code == "EREDIRECT", tostring(err))
        assert(err.message:find("only http and https", 1, true), err.message)
        "#,
    );
    let seen = server.seen();
    let after = |path: &str| {
        let i = seen.iter().position(|s| s.path() == path).unwrap();
        seen[i + 1].clone()
    };
    for path in ["/301", "/303"] {
        let request = after(path);
        assert!(request.line.starts_with("GET /end"), "{}", request.line);
        assert_eq!(request.header("content-type"), None);
        assert_eq!(request.header("authorization").unwrap(), "a");
        assert!(request.body.is_empty());
    }
    let request = after("/307");
    assert_eq!(
        (&request.line[..], &request.body[..]),
        ("POST /end", &b"data"[..])
    );
    // Secrets stay with their server.
    let request = &other.seen()[0];
    assert_eq!(request.header("authorization"), None);
    assert_eq!(request.header("cookie"), None);
    assert_eq!(seen.iter().filter(|s| s.path() == "/loop").count(), 4);
}

#[test]
fn a_password_in_the_address_is_sent_but_not_shown() {
    let server = Server::fixed("200 OK", "", b"");
    let t = Test::new(&server);
    t.run(r#"assert(request((base:gsub("//", "//user:pass@"))).url == base .. "/")"#);
    let sent = server.seen()[0].header("authorization");
    assert_eq!(sent.unwrap(), "Basic dXNlcjpwYXNz");
    // `me@home` and `p@ss:ü/`. An address must have some of these encoded.
    t.run(r#"assert(request((base:gsub("//", "//me%%40home:p%%40ss%%3A%%C3%%BC%%2F@"))))"#);
    let sent = server.seen()[1].header("authorization");
    assert_eq!(sent.unwrap(), "Basic bWVAaG9tZTpwQHNzOsO8Lw==");
    // The app's own header counts more.
    t.run(
        r#"assert(request((base:gsub("//", "//user:pass@")), { headers = { Authorization = "Bearer x" } }))"#,
    );
    let sent = server.seen()[2].header("authorization");
    assert_eq!(sent.unwrap(), "Bearer x");
}

#[test]
fn failures_are_error_tables() {
    let server = Server::new(|request, stream| match request.path() {
        "/garbage" => {
            let _ = stream.write_all(b"this is not HTTP\r\n\r\n");
        }
        "/short" => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc");
        }
        "/slow" => std::thread::sleep(Duration::from_secs(5)),
        _ => {}
    });
    let t = Test::new(&server);
    // A port that nobody listens to.
    let free = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    t.rt.lua().globals().set("free", port).unwrap();
    t.run(
        r#"
        local function fails(url, opts, code, message)
          local res, err = request(url, opts)
          assert(res == nil, url)
          assert(err.code == code, url .. ": " .. tostring(err))
          assert(err.message:find(message, 1, true), err.message)
        end
        fails("http://127.0.0.1:" .. free, nil, "ECONNREFUSED", "127.0.0.1 refused the connection")
        -- Longer than a name can be, so nobody is asked.
        fails("http://" .. ("a"):rep(70) .. ".invalid/", nil, "ENOTFOUND", "unknown host: aaa")
        fails(base .. "/garbage", nil, "EPROTO", "no valid HTTP response")
        fails(base .. "/short", nil, "ECONNRESET", "before the response was complete")
        fails(base .. "/nothing", nil, "ECONNRESET", "before the response was complete")
        fails(base .. "/slow", { timeout = 50 }, "ETIMEDOUT", "no complete response within 50 ms")
        "#,
    );
}

#[test]
fn a_certificate_that_the_system_does_not_trust_is_refused() {
    use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
    // For localhost, valid for 100 years, signed by itself. For this test only.
    let cert = CertificateDer::from(&include_bytes!("testdata/self-signed.cert.der")[..]);
    let key = PrivatePkcs8KeyDer::from(&include_bytes!("testdata/self-signed.key.der")[..]);
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert], key.into())
        .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let received = Arc::new(Mutex::new(Vec::new()));
    let log = received.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let connection = rustls::ServerConnection::new(config.clone()).unwrap();
            let mut tls = rustls::StreamOwned::new(connection, stream.unwrap());
            let _ = tls.read_to_end(&mut log.lock().unwrap());
        }
    });
    let t = Test::new(&Server {
        port,
        seen: Arc::default(),
    });
    t.run(
        r#"
        local url = base:gsub("http://127.0.0.1", "https://localhost")
        local res, err = request(url, { headers = { Authorization = "secret" } })
        assert(not res and err.code == "ETLS", tostring(err))
        assert(err.message:find("certificate", 1, true), err.message)
        "#,
    );
    assert_eq!(*received.lock().unwrap(), b"");
}

#[test]
fn wrong_arguments_raise_errors_at_the_callers_line() {
    let server = Server::fixed("200 OK", "", b"");
    let t = Test::new(&server);
    for (call, message) in [
        ("request()", "url must be a string, got nil"),
        (
            "request('example')",
            "url 'example': relative URL without a base",
        ),
        (
            "request('ftp://x')",
            "url 'ftp://x': only http and https addresses work",
        ),
        ("request(base, { nope = 1 })", "unknown option 'nope'"),
        (
            "request(base, { body = {} })",
            "opts.body must be a string, got table",
        ),
        ("request(base, { method = 'A B' })", "invalid method 'A B'"),
        (
            "request(base, { timeout = 0 })",
            "opts.timeout must be at least 1",
        ),
        (
            "request(base, { max_bytes = -1 })",
            "opts.max_bytes must be a non-negative number",
        ),
        (
            "request(base, { headers = { ['a b'] = 'x' } })",
            "invalid name 'a b'",
        ),
        (
            "request(base, { headers = { a = 'x\\r\\nb: y' } })",
            "headers['a'] has a line break",
        ),
        (
            "request(base, { headers = { a = true } })",
            "headers['a'] must be a string",
        ),
        (
            "request(base, { headers = { ['Content-Length'] = 1 } })",
            "is set by LuaGPUI",
        ),
        (
            "request(base, { path = 'x', on_data = print })",
            "can't be used together",
        ),
        (
            "request(base)",
            "pass a callback, or call it inside gpui.async.run",
        ),
        (
            "gpui.http.set_user_agent({})",
            "name must be a string, got table",
        ),
        (
            "gpui.http.set_user_agent('a\\nb')",
            "name must be printable ASCII",
        ),
    ] {
        let error = t.raises(&format!("\n{call}"));
        assert!(error.contains("user.lua:2: gpui.http."), "{call}: {error}");
        assert!(error.contains(message), "{call}: {error}");
    }
    assert!(server.seen().is_empty());
}

/// Answers at once with the start of a body that never ends.
fn endless() -> (Server, Arc<Mutex<u32>>) {
    let closed = Arc::new(Mutex::new(0));
    let count = closed.clone();
    let server = Server::new(move |_, stream| {
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\nstart");
        // Ends when the client closes the connection.
        let _ = stream.read(&mut [0]);
        *count.lock().unwrap() += 1;
    });
    (server, closed)
}

pub(crate) fn wait_for(what: &str, condition: impl Fn() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(10), "no {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn cancelling_closes_the_connection_and_answers_once() {
    let (server, closed) = endless();
    let t = Test::new(&server);
    t.start(
        r#"
        answers, chunks = 0, 0
        handle = request(base, {
          on_data = function(chunk) chunks = chunks + 1 handle:cancel() end,
        }, function(err, res) answers = answers + 1 finish(err, res) end)
        "#,
    );
    t.wait_until("done");
    t.run(
        r#"
        assert(chunks == 1 and answers == 1)
        assert(result[1].code == "ECANCELED" and result[2] == nil)
        handle:cancel()
        "#,
    );
    wait_for("closed connection", || *closed.lock().unwrap() == 1);
    // Cancelled before it begins: no connection at all.
    t.start("done = false; request(base, finish):cancel()");
    t.wait_until("done");
    assert_eq!(t.eval::<String>("result[1].code"), "ECANCELED");
    assert_eq!(server.seen().len(), 1);
    wait_for("end of the task", || {
        t.cx.run_until_parked();
        task_count(t.rt.lua()) == 0
    });
}

#[test]
fn a_request_ends_with_its_component() {
    let (server, closed) = endless();
    let t = Test::new(&server);
    t.start(
        r#"
        local C = gpui.component({
          mount = function(self)
            self:async(function()
              request(base)
              resumed = true
            end)
          end,
          render = function() return "x" end,
        })
        shown = true
        win = gpui.api.open_window({ render = function() return shown and C() or "gone" end })
        "#,
    );
    wait_for("request", || server.seen().len() == 1);
    t.start("shown = false gpui.api.notify(win)");
    wait_for("closed connection", || *closed.lock().unwrap() == 1);
    // The request's thread may be about to wake the task.
    wait_for("end of the task", || {
        t.cx.run_until_parked();
        task_count(t.rt.lua()) == 0
    });
    assert!(!t.eval::<bool>("resumed or false"));
    assert_eq!(take_reported(), Vec::<String>::new());
}

#[test]
fn quitting_the_app_ends_requests() {
    let (server, closed) = endless();
    let t = Test::new(&server);
    t.start("request(base, function() called = true end)");
    wait_for("request", || server.seen().len() == 1);
    let started = Instant::now();
    t.cx.quit();
    // gpui drops the future of a cancelled task in its next turn.
    t.cx.run_until_parked();
    assert!(started.elapsed() < Duration::from_secs(2));
    wait_for("closed connection", || *closed.lock().unwrap() == 1);
    assert!(!t.eval::<bool>("called or false"));
}

#[test]
fn on_data_gets_the_body_as_it_arrives() {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let rx = Mutex::new(rx);
    let server = Server::new(move |request, stream| {
        if request.path() == "/404" {
            return respond(stream, "404 Not Found", "", b"sorry");
        }
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
        let _ = stream.write_all(b"3\r\none\r\n");
        // The rest only once Lua has seen the first part.
        rx.lock().unwrap().recv().unwrap();
        let _ = stream.write_all(b"3\r\ntwo\r\n0\r\n\r\n");
    });
    let t = Test::new(&server);
    t.start(
        r#"
        got = ""
        request(base, { on_data = function(chunk) got = got .. chunk end }, finish)
        "#,
    );
    t.wait_until("got == 'one'");
    assert!(!t.eval::<bool>("done or false"));
    tx.send(()).unwrap();
    t.wait_until("done");
    t.run(
        r#"
        assert(got == "onetwo" and result[2].status == 200 and result[2].body == nil)
        local res = request(base .. "/404", { on_data = function() error("not for errors") end })
        assert(res.status == 404 and res.body == "sorry")
        "#,
    );
}

#[test]
fn a_slow_reader_gets_everything_in_order() {
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let server = Server::fixed("200 OK", "", &data);
    let t = Test::new(&server);
    t.rt.lua()
        .globals()
        .set("data", t.rt.lua().create_string(&data).unwrap())
        .unwrap();
    t.run(
        r#"
        local parts, last, total = {}, 0, nil
        local res = request(base, {
          on_data = function(chunk) parts[#parts + 1] = chunk return false end,
          on_progress = function(received, of) assert(received >= last) last, total = received, of end,
        })
        assert(res.ok and #parts > 4 and table.concat(parts) == data)
        assert(last == #data and total == #data)
        "#,
    );
}

#[test]
fn saving_to_a_file() {
    let server = Server::new(|request, stream| match request.path() {
        "/404" => respond(stream, "404 Not Found", "", b"sorry"),
        "/short" => {
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc");
        }
        _ => respond(stream, "200 OK", "", b"new"),
    });
    let t = Test::new(&server);
    let dir = TempDir::new("http");
    let globals = t.rt.lua().globals();
    globals.set("dir", dir.path().to_str().unwrap()).unwrap();
    t.run(
        r#"
        local path = dir .. "/file"
        assert(gpui.fs.write_sync(path, "old"))
        local function content() return gpui.fs.read_sync(path) end

        -- What fails leaves the file alone.
        local res, err = request(base .. "/404", { path = path })
        assert(res.status == 404 and res.body == "sorry" and res.path == nil)
        res, err = request(base .. "/short", { path = path })
        assert(not res and err.code == "ECONNRESET", tostring(err))
        res, err = request(base, { path = path, max_bytes = 2 })
        assert(not res and err.code == "EFBIG", tostring(err))
        assert(content() == "old")

        local calls = {}
        res, err = request(base, {
          path = path, on_progress = function(...) calls[#calls + 1] = { ... } end,
        })
        assert(res and res.path == path and res.body == nil, tostring(err))
        assert(content() == "new")
        assert(calls[#calls][1] == 3 and calls[#calls][2] == 3)

        res, err = request(base, { path = dir .. "/none/file" })
        assert(not res and err.code == "ENOENT" and err.path == dir .. "/none/file")
        res, err = request(base, { path = dir })
        assert(not res and err.code == "EISDIR", tostring(err))
        assert(#gpui.fs.readdir_sync(dir) == 1, "no parts are left")
        "#,
    );
}

#[test]
fn many_requests_wait_for_their_turn() {
    let server = Server::new(|request, stream| {
        std::thread::sleep(Duration::from_millis(5));
        respond(stream, "200 OK", "", request.path().as_bytes());
    });
    let t = Test::new(&server);
    t.start(
        r#"
        count = 0
        for i = 1, 100 do
          request(base .. "/" .. i, function(err, res)
            assert(res and res.body == "/" .. i, tostring(err))
            count = count + 1
          end)
        end
        "#,
    );
    t.wait_until("count == 100");
    assert_eq!(take_reported(), Vec::<String>::new());
}

#[test]
fn proxies_from_the_environment() {
    let proxies = |vars: &[(&str, &str)]| {
        Proxies::read(|name| {
            let mut vars = vars.iter();
            vars.find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
        })
    };
    let all = proxies(&[("ALL_PROXY", "http://all:1"), ("https_proxy", "http://s:2")]);
    assert_eq!(all.http.as_deref(), Some("http://all:1"));
    assert_eq!(all.https.as_deref(), Some("http://s:2"));
    let none = proxies(&[("ALL_PROXY", "http://all:1"), ("HTTP_PROXY", "")]);
    assert_eq!(none.http, None);

    let proxies = proxies(&[
        ("HTTP_PROXY", "http://proxy:1"),
        ("NO_PROXY", "example.com, .corp,10.0.0.1:8080,*.wild"),
    ]);
    let used = |url: &str| proxies.choose(&parse_url(url).unwrap()).unwrap().is_some();
    for url in [
        "http://example.org",
        "http://notexample.com",
        "http://10.0.0.1",
        "http://localhost.org",
    ] {
        assert!(used(url), "{url}");
    }
    for url in [
        "http://example.com",
        "http://www.example.com:81",
        "http://a.corp",
        "http://a.wild",
        "http://10.0.0.1:8080",
        "http://localhost",
        "http://127.0.0.1:99",
        "http://[::1]",
        "https://example.org",
    ] {
        assert!(!used(url), "{url}");
    }
}

#[test]
fn a_request_goes_through_the_proxy() {
    use crate::http_client::{Cancel, Request, open};
    // Answers CONNECT, and then plays the server behind it.
    let proxy = Server::new(|request, stream| {
        assert_eq!(request.line, "CONNECT example.invalid:80");
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
        let mut inner = BufReader::new(stream.try_clone().unwrap());
        let request = Seen::read(&mut inner).unwrap();
        respond(stream, "200 OK", "", request.line.as_bytes());
    });
    let request = Request {
        method: ureq::http::Method::GET,
        url: parse_url("http://example.invalid/x").unwrap(),
        headers: Default::default(),
        body: None,
        timeout: Some(Duration::from_secs(5)),
        redirects: 0,
        user_agent: "test".into(),
        proxies: Proxies {
            http: Some(format!("http://127.0.0.1:{}", proxy.port)),
            ..Default::default()
        },
    };
    let mut response = open(request.clone(), &Cancel::default()).unwrap();
    assert_eq!(response.body.read().unwrap(), b"GET /x");

    let refuses = Server::fixed("403 Forbidden", "", b"");
    let proxies = Proxies {
        http: Some(format!("http://127.0.0.1:{}", refuses.port)),
        ..Default::default()
    };
    let request = Request { proxies, ..request };
    let failure = open(request, &Cancel::default()).err().unwrap();
    assert_eq!(failure.code, "EPROXY", "{failure}");
}

// ---------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------

/// A `width` x 1 bitmap.
fn bmp(width: u32) -> Vec<u8> {
    let row = (width * 3).div_ceil(4) * 4;
    let mut out = b"BM".to_vec();
    let bits = 1 | 24 << 16;
    for n in [54 + row, 0, 54, 40, width, 1, bits, 0, row, 0, 0, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    out.resize(out.len() + row as usize, 0x80);
    out
}

/// A window with a web image; `log` gets its errors, and `fallback` or
/// `loading` when Lua's element for it is drawn.
const IMAGE: &str = r#"
    log = {}
    local function probe(name)
      return gpui.component({ render = function() log[#log + 1] = name return name end })({})
    end
    win = gpui.api.open_window({ render = function()
      return gpui.ui.img({
        src = base .. "/a.bmp",
        fallback = probe("fallback"),
        on_error = function(ev) log[#log + 1] = ev.message end,
      })
    end })
"#;

impl Test {
    fn width(&self) -> Option<i32> {
        let url = format!("{}/a.bmp", self.eval::<String>("base"));
        let source = crate::element::ImgSource::Uri(url.into());
        let picture = self.rt.shared.borrow().images.inspect(&source).0?;
        Some(picture.size(0).width.into())
    }

    fn wait_for_width(&self, width: i32) {
        wait_for("picture", || {
            self.cx.run_until_parked();
            self.width() == Some(width)
        });
    }
}

#[test]
fn an_image_from_the_web_is_loaded_once_and_again_on_request() {
    let width = Arc::new(Mutex::new(3));
    let current = width.clone();
    let server = Server::new(move |_, stream| {
        respond(stream, "200 OK", "", &bmp(*current.lock().unwrap()));
    });
    let t = Test::new(&server);
    t.cx.update(|cx| cx.set_http_client(t.rt.http_client()));
    t.start("gpui.http.set_user_agent('pictures/1')");
    t.start(IMAGE);
    t.wait_for_width(3);
    for _ in 0..3 {
        t.start("gpui.api.notify(win)");
    }
    assert_eq!(server.seen().len(), 1);
    assert_eq!(server.seen()[0].header("user-agent").unwrap(), "pictures/1");

    *width.lock().unwrap() = 5;
    t.start("gpui.api.reload_image(base .. '/a.bmp') return false");
    t.wait_for_width(5);
    t.start("gpui.api.notify(win)");
    assert_eq!(server.seen().len(), 2);
    assert_eq!(t.eval::<usize>("#log"), 0);
    // Nobody shows it: nothing happens.
    t.start("gpui.api.reload_image(base .. '/b.bmp')");
    assert_eq!(server.seen().len(), 2);
    assert_eq!(take_reported(), Vec::<String>::new());
}

#[test]
fn a_failed_image_can_be_retried() {
    let works = Arc::new(Mutex::new(false));
    let ok = works.clone();
    let server = Server::new(move |_, stream| match *ok.lock().unwrap() {
        true => respond(stream, "200 OK", "", &bmp(4)),
        false => respond(stream, "503 Service Unavailable", "", b"<html>"),
    });
    let t = Test::new(&server);
    t.cx.update(|cx| cx.set_http_client(t.rt.http_client()));
    t.start(IMAGE);
    t.wait_until("#log >= 2");
    let log = || t.eval::<String>("table.concat(log, '|')");
    assert!(
        log().contains("the server answered 503 Service Unavailable"),
        "{}",
        log()
    );
    assert!(log().contains("fallback"), "{}", log());
    // Rendering doesn't ask again.
    t.start("gpui.api.notify(win)");
    assert_eq!(server.seen().len(), 1);

    t.start("log = {} gpui.api.reload_image(base .. '/a.bmp')");
    t.wait_until("table.concat(log):find('503')");
    assert_eq!(server.seen().len(), 2);

    *works.lock().unwrap() = true;
    t.start("log = {} gpui.api.reload_image(base .. '/a.bmp')");
    t.wait_for_width(4);
    assert!(!log().contains("503"), "{}", log());
}

#[test]
fn an_image_that_is_too_large_is_not_downloaded() {
    let server = Server::new(|_, stream| {
        let size = 33 * 1024 * 1024;
        let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n");
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.read(&mut [0]);
    });
    let t = Test::new(&server);
    t.cx.update(|cx| cx.set_http_client(t.rt.http_client()));
    t.start(IMAGE);
    t.wait_until("table.concat(log):find('exceeds the limit')");
}

#[test]
fn reload_image_wants_a_web_address() {
    let t = Test::new(&Server::fixed("200 OK", "", b""));
    let error = t.raises("\ngpui.api.reload_image('a.png')");
    assert!(
        error.contains("user.lua:2: reload_image: 'a.png' is not a web address"),
        "{error}"
    );
}

/// A host may have set a client of its own.
#[test]
fn attaching_leaves_the_http_client_of_the_app() {
    let cx = TestAppContext::single();
    cx.update(|cx| {
        let before = cx.http_client();
        crate::Host::new().attach(cx).unwrap();
        assert!(Arc::ptr_eq(&before, &cx.http_client()));
    });
}
