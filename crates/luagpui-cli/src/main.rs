//! `luagpui [--watch] [--] [file.lua [args...]]`: run a LuaGPUI app. Without a
//! file, runs `init.lua` from the current directory (like Neovim's config
//! entry point). The arguments after the file go to Lua's `arg` table.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: luagpui [--watch] [--] [file.lua [args...]]\n       luagpui --types-path\n\nRuns file.lua, or ./init.lua when no file is given, then\nsources plugin/*.lua next to it. The args are passed to Lua as the\n`arg` table (arg[0] is the file) and as gpui.argv.\n--watch reloads Lua files when they change. Options come before the file;\n`--` ends them. --types-path prints the directory of the\nLuaLS annotations (for workspace.library).";

/// The `types/` directory of the source tree this binary was built from.
const TYPES_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../types");

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    let mut watch = false;
    // Options come first; the first other word is the script.
    while let Some(arg) = args.peek() {
        match arg.as_str() {
            "--watch" => watch = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--types-path" => {
                return match Path::new(TYPES_DIR).canonicalize() {
                    Ok(dir) => {
                        println!("{}", dir.display());
                        ExitCode::SUCCESS
                    }
                    Err(_) => {
                        eprintln!("luagpui: the types directory {TYPES_DIR} no longer exists");
                        ExitCode::FAILURE
                    }
                };
            }
            "--" => {
                args.next();
                break;
            }
            other if other.starts_with("--") => {
                eprintln!("luagpui: unknown option {other}\n\n{USAGE}");
                return ExitCode::from(2);
            }
            _ => break,
        }
        args.next();
    }
    let script = args
        .next()
        .map_or_else(|| PathBuf::from("init.lua"), PathBuf::from);
    let script_args: Vec<String> = args.collect();
    if !script.is_file() {
        eprintln!("luagpui: {} not found\n\n{USAGE}", script.display());
        return ExitCode::from(2);
    }
    // The script's directory is the first runtime path entry: its lua/ is
    // require-able and its plugin/*.lua load after the script.
    luagpui::Host::new()
        .init(script)
        .args(script_args)
        .watch(watch)
        .run();
    ExitCode::SUCCESS
}
