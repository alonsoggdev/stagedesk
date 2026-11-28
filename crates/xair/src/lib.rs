//! Control de la Behringer XR18 por OSC: mensajes, direcciones, conversiones y cliente con reconexión.

pub mod client;
pub mod osc;
pub mod params;

pub use client::{Config, Info, Mixer, State, Status, Timing, DEFAULT_PORT};
pub use osc::{Arg, Msg};
