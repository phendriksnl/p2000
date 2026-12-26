//! FLEX-framelaag: van bits naar berichten. **Stub**: alleen de vorm staat vast.
//!
//! Stappen (BOUWPLAN fase 2-3):
//! 1. Bitsync (afwisselend 1010...) en het 16-bits A-woord zoeken dat snelheid en
//!    aantal niveaus aangeeft ([`SYNC_CODES`]).
//! 2. Frame Information Word (FIW) lezen: cyclus en frame.
//! 3. Per blok (11 blokken van 8 codewoorden) de-interleaven, BCH-corrigeren.
//! 4. Block Information Word, adresveld, vectorveld en berichtveld ontleden.
//! 5. Alfanumerieke tekst: 7-bits tekens, 3 per codewoord.

use crate::Bericht;

/// Vast markeerwoord in de sync, tussen het A-woord (16 bits) en zijn complement (16 bits).
/// Bevestigd met een eigen opname (26-12-2026): elke 3000 symbolen, na de slicer `freq < 0 → 1`.
pub const SYNC_MARKER: u32 = 0xA6C6_AAAA;

/// A-woordcodes per modus, overgenomen uit de publieke multimon-ng-broncode.
/// `0x870C` (1600/2) is bevestigd met een eigen opname (26-12-2026); de andere zijn nog **te verifiëren**.
pub const SYNC_CODES: [(u16, u32, u32); 5] = [
    (0x870C, 1600, 2),
    (0xB068, 1600, 4),
    (0x7B18, 3200, 2),
    (0xDEA0, 3200, 4),
    (0x4C7C, 3200, 4),
];

/// Toestand van de decoder tussen aanroepen (bits komen in stukken binnen).
#[derive(Debug, Default)]
pub struct Decoder {
    schuif: u64,
    bits_gezien: u64,
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Voer gedemoduleerde bits in (één bit per byte, 0 of 1).
    /// Geeft complete berichten terug. Nu nog: altijd leeg.
    pub fn voer_bits(&mut self, bits: &[u8]) -> Vec<Bericht> {
        for &b in bits {
            self.schuif = (self.schuif << 1) | u64::from(b & 1);
            self.bits_gezien += 1;
        }
        Vec::new()
    }

    pub fn bits_gezien(&self) -> u64 {
        self.bits_gezien
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stub_telt_bits_en_levert_nog_niets() {
        let mut d = Decoder::new();
        assert!(d.voer_bits(&[1, 0, 1, 0]).is_empty());
        assert_eq!(d.bits_gezien(), 4);
    }
}
