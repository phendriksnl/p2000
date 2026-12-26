//! BCH(31,21)-foutcorrectie, zoals FLEX (en POCSAG) die gebruikt.
//!
//! Een FLEX-codewoord is 32 bits: 21 databits, 10 BCH-pariteitsbits en 1 even
//! pariteitsbit. Generatorpolynoom g(x) = x^10 + x^9 + x^8 + x^6 + x^5 + x^3 + 1.
//!
//! In deze module is een codewoord een `u32` met de 31 BCH-bits in bit 30..0
//! (data in bit 30..10, pariteit in bit 9..0). Hoe de bits van de lucht in die volgorde
//! komen (FLEX zendt LSB-eerst en interleavet per blok) hoort bij de framelaag en is nog
//! te verifiëren met echte opnames (BOUWPLAN fase 3).

/// g(x) als bitmasker (11 bits).
pub const GENERATOR: u32 = 0b111_0110_1001; // 0x769

const N: u32 = 31;
const K: u32 = 21;
const DATA_MASKER: u32 = (1 << K) - 1;
const WOORD_MASKER: u32 = (1 << N) - 1;

/// Rest van `waarde` (max. 31 bits) gedeeld door g(x), in GF(2).
fn rest(mut waarde: u32) -> u32 {
    for bit in (10..N).rev() {
        if waarde & (1 << bit) != 0 {
            waarde ^= GENERATOR << (bit - 10);
        }
    }
    waarde & 0x3FF
}

/// Codeer 21 databits tot een 31-bits BCH-codewoord.
pub fn codeer(data: u32) -> u32 {
    let d = (data & DATA_MASKER) << 10;
    d | rest(d)
}

/// Syndroom: 0 betekent een geldig codewoord.
pub fn syndroom(woord: u32) -> u32 {
    rest(woord & WOORD_MASKER)
}

/// Uitkomst van [`corrigeer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Correctie {
    /// Geen fouten: de 21 databits.
    Goed(u32),
    /// Eén bitfout gecorrigeerd op positie `bit`.
    Gecorrigeerd { data: u32, bit: u32 },
    /// Meer dan één fout (of een fout die niet past): niet bruikbaar.
    Onherstelbaar,
}

/// Corrigeer maximaal één bitfout.
///
/// BCH(31,21) kan er twee corrigeren; dat komt later (lookup-tabel of
/// Berlekamp-Massey), zie BOUWPLAN fase 3.
pub fn corrigeer(woord: u32) -> Correctie {
    let woord = woord & WOORD_MASKER;
    let s = syndroom(woord);
    if s == 0 {
        return Correctie::Goed(woord >> 10);
    }
    for bit in 0..N {
        if syndroom(1 << bit) == s {
            let goed = woord ^ (1 << bit);
            return Correctie::Gecorrigeerd {
                data: goed >> 10,
                bit,
            };
        }
    }
    Correctie::Onherstelbaar
}

/// Foutpatroon per syndroom voor 0, 1 of 2 bitfouten (BCH(31,21) heeft d = 5, dus die zijn uniek).
fn foutpatronen() -> &'static [u32; 1024] {
    static TABEL: std::sync::OnceLock<[u32; 1024]> = std::sync::OnceLock::new();
    TABEL.get_or_init(|| {
        let mut t = [u32::MAX; 1024];
        t[0] = 0;
        for i in 0..N {
            t[syndroom(1 << i) as usize] = 1 << i;
            for j in i + 1..N {
                let e = (1u32 << i) | (1 << j);
                t[syndroom(e) as usize] = e;
            }
        }
        t
    })
}

/// Corrigeer maximaal twee bitfouten: `(data, aantal_fouten)`, of `None` als het niet lukt.
pub fn corrigeer2(woord: u32) -> Option<(u32, u32)> {
    let woord = woord & WOORD_MASKER;
    let e = foutpatronen()[syndroom(woord) as usize];
    (e != u32::MAX).then(|| ((woord ^ e) >> 10, e.count_ones()))
}

/// Codewoord zoals het van de lucht komt (bit 0 = eerst ontvangen: FLEX zendt LSB-eerst) → het 31-bits
/// woord in de volgorde van deze module. Bit 31 (de pariteit) valt weg.
/// Bevestigd met eigen opnames (26-12-2026): 100 % geldige codewoorden in sterke frames.
pub fn uit_lucht(ruw: u32) -> u32 {
    (ruw & 0x7FFF_FFFF).reverse_bits() >> 1
}

/// Omgekeerde van [`uit_lucht`], met de even pariteit in bit 31.
pub fn naar_lucht(woord: u32) -> u32 {
    let w = (woord & WOORD_MASKER) << 1;
    let ruw = w.reverse_bits();
    ruw | ((ruw.count_ones() & 1) << 31)
}

/// Corrigeer een codewoord van de lucht (tot twee fouten). Geeft de 21 databits in luchtvolgorde
/// (bit 0 = eerst ontvangen, zoals de FLEX-velden ze definiëren) en het aantal gecorrigeerde bits.
pub fn corrigeer_lucht(ruw: u32) -> Option<(u32, u32)> {
    corrigeer2(uit_lucht(ruw)).map(|(data, n)| (data.reverse_bits() >> 11, n))
}

/// Codeer 21 databits (luchtvolgorde) tot een codewoord zoals het over de lucht gaat.
pub fn codeer_lucht(data: u32) -> u32 {
    naar_lucht(codeer((data & DATA_MASKER).reverse_bits() >> 11))
}

/// Even pariteit over alle 32 bits klopt.
pub fn pariteit_klopt(woord32: u32) -> bool {
    woord32.count_ones().is_multiple_of(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codewoorden_hebben_syndroom_nul() {
        for data in [0, 1, 0x15_5555, 0x0A_AAAA, DATA_MASKER, 0x12_3456] {
            assert_eq!(syndroom(codeer(data)), 0, "data {data:#x}");
        }
    }

    #[test]
    fn elke_enkele_bitfout_wordt_gecorrigeerd() {
        let data = 0x1A_2B3C & DATA_MASKER;
        let woord = codeer(data);
        for bit in 0..N {
            match corrigeer(woord ^ (1 << bit)) {
                Correctie::Gecorrigeerd { data: d, bit: b } => {
                    assert_eq!(d, data);
                    assert_eq!(b, bit);
                }
                other => panic!("bit {bit}: {other:?}"),
            }
        }
    }

    #[test]
    fn foutloos_woord_blijft_goed() {
        assert_eq!(corrigeer(codeer(42)), Correctie::Goed(42));
    }

    #[test]
    fn twee_bitfouten_worden_gecorrigeerd() {
        let data = 0x0F_0F0F;
        let w = codeer(data);
        for i in 0..N {
            for j in i + 1..N {
                assert_eq!(corrigeer2(w ^ (1 << i) ^ (1 << j)), Some((data, 2)));
            }
        }
        assert_eq!(corrigeer2(w), Some((data, 0)));
    }

    #[test]
    fn lucht_volgorde_heen_en_terug() {
        for data in [0u32, 1, 0x1F_FFFF, 0x12_3456, 0x0A_5A5A] {
            let ruw = codeer_lucht(data);
            assert!(pariteit_klopt(ruw));
            assert_eq!(corrigeer_lucht(ruw), Some((data, 0)));
            assert_eq!(corrigeer_lucht(ruw ^ (1 << 3) ^ (1 << 17)), Some((data, 2)));
            // databits staan in de laagste 21 bits, eerst ontvangen = bit 0
            assert_eq!(ruw & 0x1F_FFFF, data);
        }
    }

    #[test]
    fn syndromen_van_enkele_fouten_zijn_uniek() {
        let mut gezien = std::collections::HashSet::new();
        for bit in 0..N {
            assert!(gezien.insert(syndroom(1 << bit)));
        }
    }
}
