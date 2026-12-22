//! `luagpui [file.lua]`: run a LuaGPUI app. Without an argument, runs
//! `init.lua` from the current directory (like Neovim's config entry point).

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: luagpui [file.lua]\n\nRuns file.lua, or ./init.lua when no file is given, then\nsources plugin/*.lua next to it.";

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let script = match (args.next(), args.next()) {
        (Some(arg), None) if arg == "-h" || arg == "--help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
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
    luagpui::Host::new().init(script).run();
    ExitCode::SUCCESS
}
