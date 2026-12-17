//! Motor de audio de StageDeck (fase 1).
//!
//! Reproduce varias pistas ya cargadas en memoria por las salidas de una
//! interfaz de audio, con enrutado pista -> canal, clic generado y
//! estadísticas de tiempo real. Nada de lo que corre en el hilo de audio
//! reserva memoria ni usa bloqueos.

pub mod devices;
#[cfg(not(target_os = "android"))]
pub mod midi;
pub mod player;
#[cfg(not(target_os = "android"))]
pub mod recorder;
pub mod stretch;
pub mod testgen;
pub mod wav;

pub use player::{Click, Clip, Item, Options, Player, PosMode, Program, Shared, Song, StreamInfo, Track, MAX_ITEMS};
