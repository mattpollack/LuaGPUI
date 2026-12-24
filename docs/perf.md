# Performance: what Lua costs

A frame that runs Lua `render` for the whole window takes about twice the work
of the same view written in Rust, and 1.8 times with styles made by
`gpui.style`. For 1,000 nodes that is 1.4 ms against 0.7 ms, so it fits a
120 Hz frame (8.3 ms). 10,000 nodes take about 17 ms, which is just too long for
a 60 Hz frame; in Rust they take 8.5 ms. The difference is building the
description tree: creating Lua tables, strings and element objects. Parsing
styles used to be the largest part and is now almost gone.

## Running the benchmarks

```sh
cargo bench -p luagpui-bench                    # everything, about 5 minutes
cargo bench -p luagpui-bench -- 'frame/.*/1000$'  # a regex picks benchmarks
```

The workloads are in `crates/luagpui-bench/src/` (`workloads.lua` and the same
UI in `lib.rs`), the measurements in `benches/ui.rs`. A summary table is
printed at the end.

## Method

- Apple M1 Pro (6 performance cores), 16 GB, macOS 27.3, Rust 1.100.1, release
  build, gpui 0.3.0, LuaJIT, 22 December 2026.
- Criterion with gpui's own headless benchmark app (`bench-support`): the
  production draw path with the platform's text system. GPU work is not
  included; it is the same for Lua and Rust.
- 10 samples per benchmark, each in a fresh app and Lua state after at least
  50 ms of warm-up. Lua garbage collection runs as it would in an app.
- Other programs were using the machine heavily. **Instructions** (retired by
  the main thread) repeated within 1% between two full runs, except
  `click/*/10` (6%), so prefer them for comparisons. **Wall time** varied by up
  to 2 to 3 times in places; the tables give the lower of the two runs'
  medians. The 95th percentile is not reported for the same reason.
- Measured on main at d68763d with the changes of T-024 merged. "Before" is
  d68763d without them.
- The tree of *n* nodes is a column of *n* / 5 rows. A row is a `div` with 7
  style keys, holding a label and a badge (`div`s with 2 and 5 keys) with a
  string each. Rows below the window's edge are laid out like the others, in
  Lua and in Rust. There are no handlers or `hover` styles in it.

## Results

Full frame: render, layout and paint, in thousands of instructions. "Prestyled"
is the same Lua tree with its four styles made once by `gpui.style`.

| nodes | Rust | Lua | ratio | Lua, prestyled | ratio |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 10 | 133 | 238 | 1.8 | 217 | 1.6 |
| 100 | 1,143 | 2,007 | 1.8 | 1,821 | 1.6 |
| 1,000 | 8,626 | 17,152 | 2.0 | 15,365 | 1.8 |
| 10,000 | 83,497 | 168,324 | 2.0 | 151,345 | 1.8 |

In µs, from one run on a busy machine:

| nodes | Rust | Lua | Lua, prestyled |
| ---: | ---: | ---: | ---: |
| 10 | 11.3 | 21.8 | 25.8 |
| 100 | 107 | 185 | 165 |
| 1,000 | 721 | 1,406 | 1,206 |
| 10,000 | 8,547 | 16,898 | 16,687 |

Where a Lua frame goes (thousands of instructions):

| nodes | Lua `render` builds the tree | the same, prestyled | of which plain Lua (tables, strings) | description to gpui elements | Rust builds the same elements | whole frame if `render` returns a kept tree |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 10 | 95 | 75 | 21 | 28 | 20 | 144 |
| 100 | 841 | 662 | 82 | 211 | 186 | 1,159 |
| 1,000 | 8,505 | 6,704 | 1,136 | 2,102 | 2,080 | 8,646 |
| 10,000 | 84,502 | 67,662 | 12,539 | 21,086 | 21,045 | 83,738 |

The two element columns have the harness's 29k subtracted. A frame with a kept
tree costs the same as Rust.

Other paths:

| | Rust µs | Lua µs | Rust k instr. | Lua k instr. | ratio (instr.) |
| --- | ---: | ---: | ---: | ---: | ---: |
| click, handler, re-render, 10 nodes | 55.2 | 63.1 | 678 | 812 | 1.2 |
| click, handler, re-render, 1,000 nodes | 732 | 1,435 | 8,794 | 17,398 | 2.0 |
| list of 100,000 rows, 40 visible | 245 | 436 | 2,920 | 4,920 | 1.7 |

An async callback re-renders every Lua window, unless it returns `false`. With
windows of 100 nodes, a callback that does nothing costs:

| windows | µs | k instr. |
| ---: | ---: | ---: |
| 1 | 176 | 2,000 |
| 5 | 850 | 9,950 |
| 20 | 3,478 | 39,972 |

That is the cost when every window draws. gpui draws a window that isn't the
active one at most 30 times a second, so in practice the cost is spread out.

### Components

100 counters in a window, of which one changes (`one_of_100_counters`):

| | µs | k instr. | allocations |
| --- | ---: | ---: | ---: |
| Lua, one window `render` | 750 | 9,076 | 3,764 |
| Lua, a component per counter, `self:set` on one | 557 | 6,093 | 1,091 |
| Rust, an entity per counter | 531 | 5,324 | 1,038 |

With components, the update takes two thirds of the work of a window render, and
14% more than Rust. The rest is the frame itself. **Layout and paint still cover
the whole window**: a component that changed re-renders alone in Lua, but gpui
asks every other view for its elements again, so every kept description is
converted, laid out and painted. The time therefore still grows with the size of
the window. Cached components avoid that.

### Cached components (T-025)

`Counter(props, { cached = { w = "full", h = 7 } })` uses gpui's view caching: a
component that didn't change reuses its layout and paint from the previous frame.
Measured in one session (two runs, instructions within 1%), so the numbers without
caching differ slightly from the table above:

| | k instr. | cached | | allocations | cached |
| --- | ---: | ---: | ---: | ---: | ---: |
| one of 100 counters changes, Lua | 6,160 | 2,296 | -63% | 1,091 | 394 |
| the same, Rust | 5,350 | 1,757 | -67% | 1,038 | 240 |
| a counter next to a pane of 1,000 nodes changes, Lua | 9,030 | 851 | -91% | 1,500 | 92 |
| the same, Rust | 8,841 | 777 | -91% | 2,042 | 49 |

In wall time, on a busy machine: 531 to 199 µs for the counters, 813 to 80 µs for
the pane.

- The window still builds and lays out a box for each counter. The painted primitives of a reused
  component are copied into the new frame and sorted into its layers, so the cost
  still grows with the window, only more slowly.
- Before T-025, this page gave 3,402k for the Rust counters with caching. There the
  column shrank the cached counters, whose contents it doesn't know, until all 100
  were visible and painted. Now they keep their height, as they do without caching
  and in Lua.
- A component whose props change is drawn once more than needed: gpui can't be told
  during a frame that a view changed, so LuaGPUI draws it without the cache, and
  gpui has nothing to reuse in the next frame. The Lua `render` runs only once.
- The option costs nothing measurable where it isn't used: `frame/lua/1000` takes
  17,352k instructions, against 17,152k in the table above, about the 1% that runs
  differ by.

### Theme colors (T-031)

A color like `"@accent"` stays a name in the element and becomes a value when the
view is converted to gpui elements. Thousands of instructions, one run each on a
busy machine; "before" is bdb0c50, measured in the same session. "Theme colors"
is the same tree with every color replaced by a name (`lua_themed`,
`lua_themed_prestyled`):

| | before | after | after, theme colors |
| --- | ---: | ---: | ---: |
| `frame/lua/1000` | 17,414 | 17,375 | 17,458 |
| `frame/lua_prestyled/1000` | 15,566 | 15,551 | 15,567 |
| `frame/lua_kept/1000` | 8,786 | 8,826 | |
| `lua_tree/1000` | 8,457 | 8,538 | 8,561 |
| `list/lua` | 4,972 | 4,736 | |
| `div` with 7 style keys (x1,000) | 8,119 | 8,275 | |

The 1,000-node frames differ by less than the 1% that runs differ by, with names or
without. (The list came out 5% cheaper, which nothing in the change explains.) Building a `div` with a plain style table may have become up to 2% more
expensive. The number of allocations is the same. A remembered style with names
keeps its finished `StyleRefinement`s until the theme changes, so only the first
frame after a change makes them again.

### Widgets (T-034)

1,000 buttons in a window, each with a label, `on_click`, `hover` and `active`
(`1000_buttons`): `gpui.ui.button`, and the same button written by hand as a focusable
`div`. One run on a busy machine:

| | whole frame, k instr. | of which Lua `render` | allocations in the frame |
| --- | ---: | ---: | ---: |
| `gpui.ui.button` | 59,563 | 22,751 | 33,028 |
| by hand, `style = { ... }` in `render` | 63,988 | 27,218 | 34,053 |
| by hand, one `gpui.style` | 54,164 | 17,292 | 27,827 |
| the same with `focus_ring = true` | 55,740 | 19,007 | 28,874 |

A widget takes 7% less than a button with its style table in `render`, because its
styles are made once, and 10% more than the best one written by hand (7% with the
focus ring, which the widget has too). That is about 5k instructions per button, for
checking the options and copying those for the outer element. In wall time the
frames took 6 to 8 ms, too noisy to rank them.

Frames without widgets cost what they did: `frame/lua/1000` 17,343k,
`frame/lua_prestyled/1000` 15,484k, `frame/lua_kept/1000` 8,711k, `list/lua` 4,723k.

### Tables and dropdowns (T-035)

A table of 100,000 rows and 5 columns with 40 rows in view (`table`): `gpui.ui.table`, and
the same rows and header by hand, with `gpui.style`s and `gpui.ui.list`. And 1,000 closed
dropdowns (`1000_dropdowns`), against a focusable `div` with the same text and a box in
place of the icon. One run on a busy machine:

| | whole frame, k instr. | of which Lua `render` | allocations in the frame |
| --- | ---: | ---: | ---: |
| `gpui.ui.table` | 9,938 | | 3,787 |
| the same by hand | 10,084 | | 4,102 |
| 1,000 `gpui.ui.dropdown`s, closed | 114,617 | 47,939 | 63,053 |
| the same by hand | 83,183 | 28,746 | 36,057 |
| 1,000 `gpui.ui.button`s | 59,755 | 22,823 | 32,895 |

The table costs what it costs by hand. A frame took about 0.9 ms.

A closed dropdown costs 1.9 buttons, or 115k instructions (roughly 15 µs). Most of that is what it shows:
two elements and an icon in a third, which by hand cost 1.4 buttons. The rest is checking the
options, two handlers, and the anchor that remembers where the element is. It checks
all its options in every frame, so one with hundreds of them costs more.

Frames without these cost what they did: `frame/lua/1000` 17,319k,
`frame/lua_prestyled/1000` 15,480k, `frame/lua_kept/1000` 8,762k, `list/lua` 4,739k.

### Layout elements (T-037)

1,000 rows in a column, each with a growing column, a spacer and a text (`1000_layout`):
with `gpui.ui.row` and the others, and as `div`s that do the same. One run on a busy
machine:

| | whole frame, k instr. | of which Lua `render` | allocations in the frame |
| --- | ---: | ---: | ---: |
| `gpui.ui.row`, `column`, `spacer` | 71,161 | 30,690 | 32,043 |
| `div`s with style tables | 80,964 | 40,433 | 37,042 |
| `div`s with styles from `gpui.style` | 62,771 | 22,493 | 25,041 |

They take 12% less than style tables in `render`, and 13% more than styles prepared by hand:
about 4k instructions for each `row` or `column` (a `spacer()` is always the same element).
That goes into reading the options, a table for those of the element, and one more where the
app adds a `style`.

### Live pictures (T-038)

A frame of a `LivePicture` is a new gpui picture (`Window::paint_image`), and the one before
is dropped. In gpui 0.3's Metal atlas, a picture of more than 512 pixels a side gets a
texture of its own. gpui can't write to it again: each frame creates a texture, copies the bytes
into it (`replaceRegion`), and releases the old texture when no frame on screen uses it. So memory
stays flat, at two to three frames.

`cargo bench -p luagpui-bench -- '^picture'` measures the main thread with gpui's Metal renderer: from the push
(the pixels come ready from another thread) through waking the window, layout, the upload and handing the frame to the
GPU, but not the GPU's own work. Two runs, load average 45 to 60:

| pixels | bytes | µs | k instr. |
| --- | ---: | ---: | ---: |
| 1200 × 800 | 3.8 MB | 1,650 to 1,850 | 5,200 |
| 2400 × 1600 | 15 MB | 4,100 to 4,800 | 20,100 |
| 3000 × 2000 | 24 MB | 5,800 to 5,900 | 31,500 |
| 1200 × 800 beside 1,000 nodes | | 2,600 to 3,200 | 14,500 |
| the same, the nodes in a cached component | | 1,700 to 2,000 | 6,200 |

The frame rate of a window on screen has not been measured: the screen was locked.

Lua isn't called (the benchmark checks that). Nearly all of it is the copy, which grows with the
number of pixels.

**Bytes or a surface?** gpui's other way is `paint_surface` with a `CVPixelBuffer`, which needs no upload.
A separate program compared the two before anything was built, with 300 frames each, 8 ms apart, at a load
average of 45. CPU time of the main thread per frame in ms, median and 95th percentile, and the
process's memory:

| pixels | nothing new | bytes | surface | memory, bytes | memory, surface |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1200 × 800 | 0.10 / 0.13 | 1.2 / 2.8 | 0.07 / 0.11 | 25 MB | 18 MB |
| 2400 × 1600 | 0.08 / 0.12 | 2.3 / 6.8 | 0.11 / 0.13 | 75 MB | 46 MB |
| 3000 × 2000 | 0.11 / 0.13 | 4.2 / 6.4 | 0.11 / 0.13 | 113 MB | 66 MB |

(The memory includes the program's own copy of the picture, and was the same before and after the 300 frames.)
Freeing the old bytes takes 0.1 to 0.3 ms of it. Off the main thread, pushing `Rgba8` costs about 0.1 ms
per megabyte for the conversion to BGRA.

So bytes fit a frame of 60 Hz (16.7 ms) at every size, with room for the rest of the window, and
were chosen: exact colors, any platform, and no rules about who may write to a buffer
when. A surface would save up to 4 to 6 ms per frame. It would take:

- frames of the format `420YpCbCr8BiPlanarFullRange`, the only one gpui's renderer takes (an IOSurface with BGRA
  isn't accepted), so half the color resolution;
- a pool of buffers: one that is on screen mustn't be drawn into, and gpui doesn't say when it is done with it;
- a dependency on `objc2-core-video`, and `unsafe` to send a buffer between threads;
- no rounded corners, since `paint_surface` has none. macOS only.

A second kind of frame in `picture.rs` could hold it; the rest would stay as it is.

**`bounds` in events** costs an element with a mouse handler about 2k instructions per frame, for the
element around it that knows its place: 1,000 buttons (`1000_buttons/frame/widget`) went from 59.8 to
61.9 million (4%). `frame/lua/1000` (17,459k) and `list/lua` (4,768k), which have no handlers, are as before.

## Top costs

From `sample` on `frame/lua/1000` (shares of the main thread's time):

1. **The Lua `render` call: 49%.** Most of it is the fixed price of an element:
   a Lua userdata with its environment table, two Rust allocations, reading
   `opts` and `children` through mlua, and collecting all that again. A `div`
   without options costs 5.8k instructions, and with a style 6.6k (`gpui.style`)
   or 8.2k (a table of 7 keys). Parsing styles is 1% of the frame.
2. **Converting descriptions to gpui elements: 10%**, as much as building the
   elements in Rust.

The rest is gpui's layout and paint.

## T-024: styles parsed once, cheaper elements

Thousands of instructions, before and after:

| | before | after | after, prestyled |
| --- | ---: | ---: | ---: |
| `frame/lua/100` | 3,224 | 2,007 (-38%) | 1,821 (-43%) |
| ratio to Rust | 2.8 | 1.8 | 1.6 |
| `frame/lua/1000` | 29,308 | 17,152 (-41%) | 15,365 (-48%) |
| ratio to Rust | 3.4 | 2.0 | 1.8 |
| allocations in `frame/lua/1000` | 17,455 | 7,638 | 6,436 |
| `frame/lua/10000` | 290,656 | 168,324 | 151,345 |
| `lua_tree/1000` | 18,734 | 8,505 | 6,704 |
| `build/convert/1000` | 4,187 | 2,132 | |
| `list/lua` | 7,447 | 4,920 | |
| 100 counters, one window `render` | 15,674 | 9,076 | |
| 100 counters as components, one changes | 7,247 | 6,093 | |
| `div` with 7 style keys (x1,000) | 31,389 | 8,219 | 6,634 |
| the same, one key different every time | | 26,112 | |
| `div` with `{ card, bg = ... }` (x1,000) | | 7,595 | |
| `div` without options (x1,000) | 5,362 | 5,835 | |

What was done:

- **`gpui.style`** returns finished `StyleRefinement`s, which elements share and
  gpui's `refine` applies.
- **Plain style tables that come back are not parsed again** (`style.lua`). See
  below.
- **Parsing is faster** for the rest: one hash lookup per key instead of several
  searches by name, and ops hold table indices, so applying them searches
  nothing. The setters work on a reference, where they used to move the
  640-byte `StyleRefinement` in and out for each op.
- **Fewer copies**: keys and text are read from the Lua string without a
  `String` in between, and up to two children need no allocation.

The small loss for a `div` without options is the Lua function around the Rust
one, and what main added to elements in the meantime.

### Remembering plain tables

A cache by table identity was rejected. Tables can change without notice (a
metatable doesn't see writes to existing keys), and it would rarely hit, because
`style = { ... }` in `render` makes a new table in every frame. A check of the
contents makes it safe, but from Rust, reading a table through mlua was already
37% of the time of a styled `div`.

So `style.lua` compares contents, and does it in Lua, where reading a table is
cheap. Parsed styles are the leaves of a tree: from the root, follow each key and
then its value. Nested tables are followed by content too, and `gpui.style`
values can't change. Every element walks its table as it is at that moment, so a
changed table leads to another leaf and **can't give a stale style**. There is
no rule for users to follow.

A table with new contents adds one node to the tree and is parsed the usual way.
Only contents that came back often enough for their whole path to exist are
kept. An animated length therefore costs about one node per frame. After 10,000
nodes the tree starts again, which bounds its memory. `img`, `svg`, `input` and
`list` always parse their tables.

### The regression after T-019

After T-019 (invalid UTF-8 is replaced instead of an error), a Lua frame took 4%
more instructions and a fifth more allocations. `LuaString::to_str`, which
borrows, had become `to_string_lossy`, which copies: once for every option key,
every style key and every text child in every frame. Borrowing in only those
three places on the old code took `frame/lua/1000` from 28,708k to 27,224k
instructions and from 17,453 to 13,647 allocations, which is all of the
regression. It is fixed: `text::lossy` and `text::shared` copy only invalid text.

## Earlier changes

Two small changes to `parse_style` came out of the first measurements. Sorting
no longer formats every op with `Debug` (only ties), and the flag and preset
lookups were remembered. They took `frame/lua/1000` from 37,656k to 27,660k.

## Proposals, by expected gain

1. **Render less.** This works today. An element built once, outside `render`,
   can be returned every frame: a window made only of such elements costs the
   same as Rust. State that changes often belongs in a component, and callbacks
   that change nothing visible should return `false`.
2. **Cache large components of known size.** This works today, too, with the
   `cached` option (see above). It pays most for large panes next to something
   that changes often. It stays an option, because the component must state its
   size.
3. **Cheaper element userdata: a few percent.** For example, look up the creator
   view once per render call instead of once per element. Most of the price is
   in mlua and Lua's garbage collector; avoiding it would mean that `gpui.ui.div`
   returns something other than a userdata.
