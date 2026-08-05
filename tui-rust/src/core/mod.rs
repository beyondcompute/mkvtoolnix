pub mod client;
/// The wire format, shared with the encoder sidecar rather than written twice:
/// it is a specification, and two implementations of it would be two chances to
/// disagree with `src/mkvtoolnix-core/rpc.cpp`, which is the one that cannot be
/// changed to match.
pub use rpc_framing as framing;
