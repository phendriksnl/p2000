//! Kern van de FLEX/P2000-decoder.
//!
//! Lagen (zie docs/ONTWERP.md):
//! 1. DSP (IQ -> FM -> symbolen): in `flex-dsp` (ook de symboolklok uit de sync).
//! 2. FLEX-protocol (symbolen na de sync -> FIW -> codewoorden -> BCH -> adressen/berichten):
//!    [`frame`] (1600/2) en [`bch`] (tot 2 bitfouten). [`decoder`] bevat de sync-constanten.
//! 3. Bericht ([`Bericht`]): wat er uiteindelijk als JSON op Zenoh/AMQP gaat.
//!
//! [`multimon`] leest de regeluitvoer van `multimon-ng -a FLEX`. Die dient als
//! referentie: de eigen decoder moet op dezelfde opname dezelfde berichten opleveren.
//!
//! De crate heeft geen afhankelijkheden, zodat hij later `no_std` (+ alloc) kan worden
//! voor de microcontroller-variant.

pub mod bch;
pub mod decoder;
pub mod dedup;
pub mod frame;
pub mod multimon;
mod types;

pub use types::{Bericht, BerichtType, Capcode, Fase, Fragment, Snelheid};
