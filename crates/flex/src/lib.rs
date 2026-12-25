//! Kern van de FLEX/P2000-decoder.
//!
//! Lagen (zie docs/ONTWERP.md):
//! 1. DSP (IQ -> FM -> symbolen -> bits): nog niet in deze crate, komt in `flex-dsp`.
//! 2. FLEX-protocol (bits -> sync -> frame -> codewoorden -> BCH -> adressen/berichten):
//!    [`bch`] werkt, [`decoder`] is nog een stub.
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
pub mod multimon;
mod types;

pub use types::{Bericht, BerichtType, Capcode, Fase, Fragment, Snelheid};
