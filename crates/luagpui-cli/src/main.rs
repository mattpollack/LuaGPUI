//! `luagpui [--watch] [file.lua]`: run a LuaGPUI app. Without an argument, runs
//! `init.lua` from the current directory (like Neovim's config entry point).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: luagpui [--watch] [file.lua]\n       luagpui --types-path\n\nRuns file.lua, or ./init.lua when no file is given, then\nsources plugin/*.lua next to it. --watch reloads Lua files when they change.\n--types-path prints the directory of the\nLuaLS annotations (for workspace.library).";

/// The `types/` directory of the source tree this binary was built from.
const TYPES_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../types");

fn main() -> ExitCode {
    let mut watch = false;
    let mut args = std::env::args_os().skip(1).filter(|arg| {
        let is_watch = arg == "--watch";
        watch |= is_watch;
        !is_watch
    });
    let script = match (args.next(), args.next()) {
        (Some(arg), None) if arg == "-h" || arg == "--help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        (Some(arg), None) if arg == "--types-path" => {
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
        (Some(arg), None) => PathBuf::from(arg),
        (None, _) => PathBuf::from("init.lua"),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if !script.is_file() {
        eprintln!("luagpui: {} not found\n\n{USAGE}", script.display());
        return ExitCode::from(2);
    }
    // The script's directory is the first runtime path entry: its lua/ is
    // require-able and its plugin/*.lua load after the script.
    luagpui::Host::new().init(script).watch(watch).run();
    ExitCode::SUCCESS
}
