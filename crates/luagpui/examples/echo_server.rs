//! A WebSocket server for `examples/websocket.lua`: sends back what it gets.
//! Only this computer can reach it.
//!
//! ```sh
//! cargo run -p luagpui --example echo_server
//! ```

use std::net::TcpListener;
use std::thread;

use tungstenite::{Message, accept};

const ADDRESS: &str = "127.0.0.1:9001";

fn main() -> std::io::Result<()> {
    let listener = TcpListener::bind(ADDRESS)?;
    println!("Listening on ws://{ADDRESS}. Ctrl-C stops it.");
    for stream in listener.incoming() {
        let stream = stream?;
        thread::spawn(move || {
            let Ok(mut ws) = accept(stream) else { return };
            println!("connected");
            // `read` fails after the end of the connection.
            while let Ok(message) = ws.read() {
                if matches!(message, Message::Text(_) | Message::Binary(_))
                    && ws.send(message).is_err()
                {
                    break;
                }
            }
            println!("disconnected");
        });
    }
    Ok(())
}
