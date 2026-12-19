//! A sidecar that re-encodes a track, speaking mkvtoolnix-core's protocol.
//!
//! It reads one file and writes another. It never touches a configuration:
//! adding the result to a merge, unticking the original and putting the new
//! track in its place are all `mkvtoolnix-core` calls, and belong to whoever is
//! driving both of us.
//!
//! The shape is deliberately the core's: `Content-Length` framing, JSON-RPC 2.0,
//! `core.hello` with capability strings, work started rather than performed with
//! progress arriving as notifications. A front-end that can drive one can drive
//! this without learning a second set of habits.

mod ffmpeg;
mod server;

fn main() {
    // One mode, for now. The argument is accepted because the core takes it and
    // a driver that spawns both should not have to remember which is which.
    let serving = std::env::args()
        .nth(1)
        .is_none_or(|argument| argument == "serve");

    if !serving {
        eprintln!("usage: mtx-encode [serve]");
        std::process::exit(2);
    }

    server::install_termination_handler();
    server::serve();
}
