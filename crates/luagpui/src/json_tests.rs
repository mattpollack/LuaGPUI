//! `gpui.json`.

use crate::runtime::Runtime;

/// Runs Lua code whose asserts are the test.
fn run(src: &str) {
    let rt = Runtime::new(None).unwrap();
    let setup = "json = gpui.json\n\
        function same(value, text, opts) local got = json.encode(value, opts) \
        assert(got == text, got) end";
    rt.lua().load(setup).exec().unwrap();
    let chunk = rt.lua().load(src).set_name("=user.lua");
    chunk.exec().unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn values_survive_a_round_trip() {
    run(r#"
        local text = [[ {"a":[1,2.5,-3,1e3],"b":{"c":null,"d":[],"e":{}},"f":"\u00e9\n\"\ud83d\ude00","g":true} ]]
        local v = assert(json.decode(text))
        assert(v.a[1] == 1 and v.a[2] == 2.5 and v.a[3] == -3 and v.a[4] == 1000 and #v.a == 4)
        assert(v.b.c == json.null and v.f == "é\n\"😀" and v.g == true)
        same(v, '{"a":[1,2.5,-3,1000],"b":{"c":null,"d":[],"e":{}},"f":"é\\n\\"😀","g":true}')
        same(json.decode("null"), "null")
        assert(json.decode("null") == json.null)
        assert(json.decode('"x"') == "x" and json.decode(" 1 ") == 1 and json.decode("false") == false)
        -- The last of two fields counts.
        assert(json.decode('{"a":1,"a":2}').a == 2)
    "#);
}

#[test]
fn null_can_be_left_out_of_objects() {
    run(r#"
        local v = json.decode('{"a":null,"b":[null,1],"c":1,"c":null}', { skip_null = true })
        assert(v.a == nil and v.c == nil and next(v) == "b")
        assert(#v.b == 2 and v.b[1] == json.null)
        assert(json.decode("null", { skip_null = true }) == json.null)
    "#);
}

#[test]
fn arrays_and_objects() {
    run(r#"
        same({}, "{}")
        same(json.array(), "[]")
        same(json.array({}), "[]")
        same({ 1, "a", { x = 1 } }, '[1,"a",{"x":1}]')
        same({ b = 1, a = 2, ["10"] = 3 }, '{"10":3,"a":2,"b":1}')
        same({ 1, json.null, 3 }, "[1,null,3]")
        same(nil, "null")
        -- A decoded array stays one when it is emptied.
        local list = json.decode("[1]")
        list[1] = nil
        same(list, "[]")
        local t = {}
        assert(json.array(t) == t and json.array(t) == t)
        -- The same table twice is no cycle.
        same({ t, t }, "[[],[]]")
        -- Methods are not data.
        same(setmetatable({ x = 1 }, { __index = { y = 2 } }), '{"x":1}')
    "#);
}

#[test]
fn numbers() {
    run(r#"
        same({ 1, -1, 0.1, 1e15, 2^53, 2^62, 1e300, -2.5e-7 },
          "[1,-1,0.1,1000000000000000,9007199254740992,4611686018427387904,1e+300,-2.5e-7]")
        -- Like JavaScript: the nearest double.
        assert(json.decode("9007199254740993") == 2^53)
        assert(json.decode("18446744073709551615") == 2^64)
        assert(json.decode("123456789012345678901234567890") == 123456789012345678901234567890)
        local v, err = json.decode("[1e999]")
        assert(v == nil and err.message:find("number out of range", 1, true), tostring(err))
    "#);
}

#[test]
fn pretty() {
    run(r#"
        same({ b = { 1, {} }, a = json.array() }, [[
{
  "a": [],
  "b": [
    1,
    {}
  ]
}]], { pretty = true })
    "#);
}

#[test]
fn decode_errors_name_the_position() {
    run(r#"
        for _, case in ipairs({
          { "", 1, 0, "EOF" },
          { '{"a":1,\n"b" 2}', 2, 5, "expected `:`" },
          { "[1,]", 1, 4, "trailing comma" },
          { "[1] x", 1, 5, "trailing characters" },
          { "nul", 1, 3, "EOF" },
          { '"a\255"', 1, 3, "unicode" },
          { '"\\ud800"', 1, 8, "" },
          { "{1:2}", 1, 2, "key must be a string" },
        }) do
          local text, line, column, message = unpack(case)
          local value, err = json.decode(text)
          assert(value == nil and err.code == "EJSON")
          local shown = ("%q: %s"):format(text, tostring(err))
          assert(err.line == line and err.column == column, shown)
          assert(err.message:find(message, 1, true), shown)
          assert(err.message:find(("at line %d column %d"):format(line, column), 1, true), shown)
        end
    "#);
}

#[test]
fn nesting_is_limited_alike_both_ways() {
    run(r#"
        local function nested(n) return ("["):rep(n) .. ("]"):rep(n) end
        local deepest = assert(json.decode(nested(127)))
        same(deepest, nested(127))
        local value, err = json.decode(nested(128))
        assert(value == nil and err.message:find("recursion limit", 1, true), tostring(err))
        assert(json.decode(nested(100000)) == nil)
        local ok, message = pcall(json.encode, { deepest })
        message = tostring(message)
        assert(not ok and message:find("more than 127 tables", 1, true), message)
    "#);
}

#[test]
fn what_has_no_json_form_is_an_error_that_names_the_place() {
    let rt = Runtime::new(None).unwrap();
    for (value, message) in [
        ("print", "a function has no JSON form"),
        (
            "{ a = { 1, print } }",
            "a function has no JSON form (at a[2])",
        ),
        ("{ x = 0/0 }", "has no JSON form (at x)"),
        ("math.huge", "the number inf has no JSON form"),
        (
            "{ s = 'ab\\255' }",
            "a string is not valid UTF-8 at byte 3 (at s)",
        ),
        ("{ ['\\255'] = 1 }", "a string is not valid UTF-8 at byte 1"),
        ("{ 1, nil, 3 }", "are not 1 to n"),
        ("{ [0] = 1 }", "are not 1 to n"),
        ("{ [1.5] = 1 }", "are not 1 to n"),
        ("{ 1, a = 2 }", "is an array and also has the key 'a'"),
        ("{ [true] = 1 }", "a boolean can't be a key"),
        (
            "(function() local t = {} t.t = t return t end)()",
            "contains itself (at t.t.t.t.t.t.t.t...)",
        ),
        ("gpui.store({})", "a userdata has no JSON form"),
    ] {
        let chunk = rt.lua().load(format!("\ngpui.json.encode({value})"));
        let error = chunk.set_name("=user.lua").exec().unwrap_err().to_string();
        assert!(
            error.contains("user.lua:2: gpui.json.encode: "),
            "{value}: {error}"
        );
        assert!(error.contains(message), "{value}: {error}");
    }
}

#[test]
fn wrong_arguments_raise_errors() {
    let rt = Runtime::new(None).unwrap();
    for (call, message) in [
        (
            "decode(nil)",
            "gpui.json.decode: text must be a string, got nil",
        ),
        ("decode('1', { luanil = true })", "unknown option 'luanil'"),
        ("encode()", "gpui.json.encode: a value is required"),
        ("encode(1, { pretty = 1 })", "opts.pretty must be a boolean"),
        ("array(1)", "gpui.json.array: t must be a table"),
        ("array(setmetatable({}, {}))", "has a metatable already"),
    ] {
        let chunk = rt.lua().load(format!("\ngpui.json.{call}"));
        let error = chunk.set_name("=user.lua").exec().unwrap_err().to_string();
        assert!(error.contains("user.lua:2: "), "{call}: {error}");
        assert!(error.contains(message), "{call}: {error}");
    }
}
