//! What Molly checks about a download before trusting it: who the server is ([`client`]), who
//! signed a program on Windows ([`signature`]), and where an archive may write ([`archive`]).

pub mod archive;
#[cfg(windows)]
pub mod signature;
mod web;

pub use web::client;
