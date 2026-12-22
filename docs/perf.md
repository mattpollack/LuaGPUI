# Performance: what Lua costs

A frame that runs Lua `render` for the whole window takes about 2.5 to 3.4
times as long as the same view written in Rust. For 1,000 nodes that is 2.1 ms
against 0.65 ms, so it fits a 120 Hz frame (8.3 ms). 10,000 nodes take 22 ms
and don't fit a 60 Hz frame; in Rust they take 7.7 ms. Almost all of the
difference is building the description tree, and the largest part of that is
parsing `style` tables.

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
- Measured at commit 19afede. After merging main at 073037b (images, text
  conversion, `gpui.fs`), a Lua frame takes 3 to 4% more instructions (28,609k
  for 1,000 nodes) and a fifth more allocations; the Rust numbers and the
  one-component update are unchanged.
- The tree of *n* nodes is a column of *n* / 5 rows. A row is a `div` with 7
  style keys, holding a label and a badge (`div`s with 2 and 5 keys) with a
  string each. Rows below the window's edge are laid out like the others, in
  Lua and in Rust. There are no handlers or `hover` styles in it.

## Results

Full frame: render, layout and paint.

| nodes | Rust µs | Lua µs | ratio | Rust k instr. | Lua k instr. | ratio |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 10 | 12.1 | 29.8 | 2.5 | 133 | 357 | 2.7 |
| 100 | 93.8 | 242 | 2.6 | 1,122 | 3,066 | 2.7 |
| 1,000 | 647 | 2,086 | 3.2 | 8,405 | 27,620 | 3.3 |
| 10,000 | 7,724 | 22,316 | 2.9 | 81,379 | 273,480 | 3.4 |

Where a Lua frame goes (thousands of instructions):

| nodes | Lua `render` builds the tree | of which plain Lua (tables, strings) | description to gpui elements | Rust builds the same elements | whole frame if `render` returns a kept tree |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 10 | 200 | 20 | 45 | 20 | 159 |
| 100 | 1,750 | 79 | 374 | 186 | 1,312 |
| 1,000 | 17,412 | 1,209 | 3,652 | 1,884 | 10,174 |
| 10,000 | 174,531 | 11,963 | 36,405 | 18,908 | 98,842 |

The two element columns have the harness's 29k subtracted.

Other paths:

| | Rust µs | Lua µs | ratio | ratio (instr.) |
| --- | ---: | ---: | ---: | ---: |
| click, handler, re-render, 10 nodes | 49.6 | 64.5 | 1.3 | 1.1 to 1.2 |
| click, handler, re-render, 1,000 nodes | 652 | 2,142 | 3.3 | 3.2 |
| list of 100,000 rows, 40 visible | 233 | 550 | 2.4 | 2.5 |

An async callback re-renders every Lua window, unless it returns `false`. With
windows of 100 nodes, a callback that does nothing costs:

| windows | µs | k instr. |
| ---: | ---: | ---: |
| 1 | 235 | 3,069 |
| 5 | 1,208 | 15,336 |
| 20 | 4,973 | 61,581 |

That is the cost when every window draws. gpui draws a window that isn't the
active one at most 30 times a second, so in practice the cost is spread out.

### Components

100 counters in a window, of which one changes (`one_of_100_counters`):

| | µs | k instr. | allocations |
| --- | ---: | ---: | ---: |
| Lua, one window `render` | 1,302 | 14,705 | 7,374 |
| Lua, a component per counter, `self:set` on one | 737 | 6,924 | 1,125 |
| Rust, an entity per counter | 524 | 5,211 | 1,038 |
| Rust, the same with gpui's view caching | 346 | 3,378 | 241 |

With components, the update takes about half the work of a window render, and
only a third more than Rust: Lua is 2.5% of the frame's samples. The rest is
the frame itself. **Layout and paint still cover the whole window**: a
component that changed re-renders alone in Lua, but gpui asks every other view
for its elements again, so every kept description is converted, laid out and
painted. The time therefore still grows with the size of the window.

## Top costs

From `sample` on `frame/lua/1000` (shares of the main thread's time; the first
two are part of the Lua `render` call, which is 61%):

1. **Parsing `style` tables: 28%.** Every key of every element is read from
   the Lua table, looked up by name, checked and sorted, every frame, though
   the result rarely changes. A `div` with a 7-key style costs 28k
   instructions, one with an empty options table 5.7k.
2. **Creating the element userdata: 13%.** One Lua userdata and one `Rc` per
   element.
3. **Converting descriptions to gpui elements: 11%.** More than half of it (6%
   of the frame) is applying the style ops, which looks every key up by name
   again. The conversion takes about twice as long as building the elements in
   Rust.

Garbage collection is 2%, and the plain Lua code about 4% (of instructions).

## Already done

Two small changes to `parse_style` came out of this. Sorting no longer formats
every op with `Debug` (only ties), and the flag and preset lookups are
remembered.

| k instructions | before | sort | sort and lookups |
| --- | ---: | ---: | ---: |
| `div` with 7 style keys (x1,000) | 52,560 | 35,181 | 28,286 |
| `frame/lua/1000` | 37,656 | 30,903 | 27,660 |

## Proposals, by expected gain

The gains are estimates from the numbers above, for `frame/lua/1000`.

1. **Parse a style once: up to 28% of the frame, plus up to 6% in the
   conversion.** For example `local row = gpui.style({ ... })`, a userdata that
   `style =` accepts next to a plain table, holding a finished
   `StyleRefinement`. Recognising plain tables that were seen before is not
   safe without a check, because Lua code can change them. If both parts are
   removed, the ratio to Rust drops from 3.3 to about 2.2.
2. **Render less.** This works today and needs only documentation. An element
   built once, outside `render`, can be returned every frame: a window made
   only of such elements costs 1.2 times Rust. State that changes often
   belongs in a component (half the work above), and callbacks that change
   nothing visible should return `false`.
3. **gpui's view caching for components: worth adding as an option, not as the
   default.** `Entity::cached` reuses the previous frame's layout and paint for
   a view that wasn't notified. In Rust it saves 35% of the instructions in the
   counter benchmark. Lua components should gain somewhat more, because their
   conversion (24% of that frame) would be skipped too. Two limits:
   - A cached view is not measured from its contents, so the component must
     state its size, for example `Counter({ key = i, size = { w = "full",
     h = 7 } })`.
   - The painted primitives are still copied into the new frame and sorted
     into its layers. That dominates what is left, so the cost keeps growing
     with the window, only more slowly.

   It pays most for large panes of known size next to something that changes
   often.
4. **Cheaper element userdata: at most 13%.** For example, look up the creator
   view once per render call instead of once per element.
5. **Function pointers in `StyleOp`: at most 6%.** `refine` then calls the
   setter without searching for its name. Not needed if proposal 1 is done for
   all styles.
