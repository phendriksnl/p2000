//! FLEX-framelaag (BOUWPLAN fase 3): van de symbolen na de sync naar berichten.
//!
//! Eén frame duurt 1,875 s (3000 symbolen op 1600 bd):
//!
//! ```text
//! sync 1: … | A (16) | marker 0xA6C6AAAA (32) | ~A (16) ‖ 16 bits | FIW (32) | sync 2 (25 ms) | data (1760 ms)
//!                                                       ‖← NA_SYNC1 symbolen, invoer van Framelaag::verwerk →
//! ```
//!
//! - Sync-bits hebben de omgekeerde polariteit van de data: in de sync is lage frequentie een 1, in FIW en data
//!   is hoge frequentie een 1.
//! - Codewoorden gaan LSB-eerst; data bij 1600/2 = 11 blokken van 8 woorden. Per blok gaan de 256 bits
//!   kolomsgewijs: bit 0 van woord 0..7, dan bit 1 van woord 0..7, enzovoort.
//! - FIW: 21 databits; cyclus = bits 4..7, frame = bits 8..14; de nibbles (plus bit 20) tellen op tot 0xF.
//! - Velden in fase A: BIW (woord 0) → adressen (vanaf `aoffset`) → vectoren (vanaf `voffset`) → berichtwoorden.
//!
//! Bevestigd met eigen opnames (26-12-2026): sync, polariteit, bitvolgorde, de-interleaving en FIW (cyclus/frame
//! klopten met de klok). De veldindeling (BIW, vector, tekst, groepen) volgt de publieke multimon-ng-bron en is
//! te verifiëren met de regressie tegen multimon-ng op dezelfde opnames.
//! Alleen 1600/2 wordt gedecodeerd; andere modi worden geteld en overgeslagen (op P2000 niet gezien).

use crate::bch;
use crate::decoder::{SYNC_CODES, SYNC_MARKER};
use crate::{Bericht, BerichtType, Capcode, Fase, Fragment, Snelheid};

/// Symbolen tussen het einde van sync 1 en het einde van het frame bij 1600/2.
pub const NA_SYNC1: usize = DATA_START + DATA_BITS;
/// Positie van het FIW na sync 1 (eerst 16 bits).
pub const FIW_START: usize = 16;
/// Begin van de data (na FIW en 25 ms sync 2 = 40 bits).
pub const DATA_START: usize = FIW_START + 32 + 40;
/// Databits bij 1600/2 (1760 ms).
pub const DATA_BITS: usize = 2816;
/// Codewoorden per fase.
pub const WOORDEN: usize = 88;

/// Eerste en laatste groepscapcode (16 groepen; korte instructies wijzen capcodes aan een groep toe).
const GROEP_MIN: u32 = 2_029_568;
const GROEP_MAX: u32 = 2_029_583;
/// Frames per uur: 15 cycli × 128 frames.
const FRAMES_PER_UUR: u32 = 15 * 128;

/// Controleer de laatste 64 sync-bits (nieuwste in bit 0): `A | marker | ~A`. Geeft het A-woord.
/// Tot 3 bitfouten in de marker en 3 tussen A en ~A.
pub fn sync_code(v: u64) -> Option<u16> {
    let marker = (v >> 16) as u32;
    let hoog = (v >> 48) as u16;
    let laag = !(v as u16);
    ((marker ^ SYNC_MARKER).count_ones() < 4 && (hoog ^ laag).count_ones() < 4).then_some(hoog)
}

/// Modus bij een A-woord (tot 3 bitfouten).
pub fn snelheid(code: u16) -> Option<Snelheid> {
    SYNC_CODES
        .iter()
        .find(|(c, _, _)| (c ^ code).count_ones() < 4)
        .and_then(|&(_, bps, niveaus)| Snelheid::uit_bps_niveaus(bps, niveaus))
}

/// Frame Information Word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fiw {
    pub cyclus: u8,
    pub frame: u8,
    /// Door BCH gecorrigeerde bits.
    pub fouten: u32,
}

/// FIW uit 32 bits van de lucht (bit 0 = eerst ontvangen).
pub fn lees_fiw(ruw: u32) -> Option<Fiw> {
    let (d, fouten) = bch::corrigeer_lucht(ruw)?;
    let som = (0..5).map(|i| (d >> (4 * i)) & 0xF).sum::<u32>() + ((d >> 20) & 1);
    (som & 0xF == 0xF).then_some(Fiw {
        cyclus: ((d >> 4) & 0xF) as u8,
        frame: ((d >> 8) & 0x7F) as u8,
        fouten,
    })
}

/// Bits → woord, eerste bit in bit 0.
pub fn woord(bits: impl IntoIterator<Item = bool>) -> u32 {
    bits.into_iter()
        .enumerate()
        .fold(0, |w, (i, b)| w | (u32::from(b) << i))
}

/// Aantal minst betrouwbare bits voor Chase-II in de framelaag (2^4 = 16 kandidaten per woord).
const CHASE_P: usize = 4;

/// FIW uit 32 zachte symbolen van de lucht (bit 0 = eerst ontvangen, `> 0.0` = bit 1).
pub fn lees_fiw_zacht(zacht: &[f32]) -> Option<Fiw> {
    if zacht.len() < 32 {
        return None;
    }
    let mut w = [0.0f32; 32];
    w.copy_from_slice(&zacht[..32]);
    let (d, fouten) = bch::chase_lucht(&w, CHASE_P)?;
    let som = (0..5).map(|i| (d >> (4 * i)) & 0xF).sum::<u32>() + ((d >> 20) & 1);
    (som & 0xF == 0xF).then_some(Fiw {
        cyclus: ((d >> 4) & 0xF) as u8,
        frame: ((d >> 8) & 0x7F) as u8,
        fouten,
    })
}

/// De-interleaving bij 1600/2 met behoud van zachte waarden (LLR / discriminator).
pub fn deinterleave_zacht(zacht: &[f32]) -> [[f32; 32]; WOORDEN] {
    let mut w = [[0.0f32; 32]; WOORDEN];
    for (c, &s) in zacht.iter().take(DATA_BITS).enumerate() {
        let idx = ((c >> 5) & !7) | (c & 7);
        w[idx][(c >> 3) & 31] = s;
    }
    w
}

/// De-interleaving bij 1600/2: 2816 databits → 88 ruwe codewoorden (luchtvolgorde).
pub fn deinterleave(bits: &[bool]) -> [u32; WOORDEN] {
    let mut w = [0u32; WOORDEN];
    for (c, &b) in bits.iter().take(DATA_BITS).enumerate() {
        let idx = ((c >> 5) & !7) | (c & 7);
        w[idx] |= u32::from(b) << ((c >> 3) & 31);
    }
    w
}

/// Uitkomst van één frame.
#[derive(Debug, Clone, Default)]
pub struct FrameUitslag {
    pub snelheid: Option<Snelheid>,
    pub fiw: Option<Fiw>,
    pub berichten: Vec<Bericht>,
    /// Codewoorden die BCH goedkeurde (met of zonder correctie) en afkeurde.
    pub woorden_goed: usize,
    pub woorden_fout: usize,
    /// Totaal gecorrigeerde bits in de data.
    pub bits_gecorrigeerd: u32,
    /// Berichten die vielen omdat een woord dat ze nodig hadden niet te corrigeren was.
    pub berichten_kapot: usize,
    /// Diagnose (zonder inhoud): per adres `(adreswoord, vectorwoord, soort, mw1, mw2)`.
    pub velden: Vec<(usize, usize, u32, i32, i32)>,
    /// Blokken (0..11) waarvan het laatste woord ruw 0 of 0xFFFFFFFF is. multimon-ng stopt daar met lezen
    /// (idle-detectie); berichten daarna mist hij.
    pub idle_blokken: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
struct Groep {
    capcodes: Vec<Capcode>,
    /// Frame (cyclus × 128 + frame) waarin het groepsbericht verwacht wordt.
    doel: Option<u32>,
}

/// Framelaag met de toestand die over frames heen loopt (groepsberichten).
#[derive(Debug, Clone, Default)]
pub struct Framelaag {
    groepen: [Groep; 16],
}

impl Framelaag {
    pub fn new() -> Self {
        Self::default()
    }

    /// Verwerk de [`NA_SYNC1`] zachte symbolen na sync 1. `zacht[i] > 0` betekent bit 1 (datapolariteit);
    /// `code` is het A-woord uit de sync.
    pub fn verwerk(&mut self, code: u16, zacht: &[f32]) -> FrameUitslag {
        let mut u = FrameUitslag {
            snelheid: snelheid(code),
            ..Default::default()
        };
        if u.snelheid != Some(Snelheid::B1600F2) || zacht.len() < NA_SYNC1 {
            return u;
        }
        let Some(fiw) = lees_fiw_zacht(&zacht[FIW_START..FIW_START + 32]) else {
            return u;
        };
        u.fiw = Some(fiw);
        self.verloop_groepen(fiw);

        let data_zacht = &zacht[DATA_START..NA_SYNC1];
        let bits: Vec<bool> = data_zacht.iter().map(|&s| s > 0.0).collect();
        let mut woorden = [None; WOORDEN];
        let ruwe = deinterleave(&bits);
        let zachte_woorden = deinterleave_zacht(data_zacht);
        u.idle_blokken = (0..11)
            .filter(|b| matches!(ruwe[b * 8 + 7], 0 | u32::MAX))
            .collect();
        for (w, zw) in woorden.iter_mut().zip(zachte_woorden.iter()) {
            match bch::chase_lucht(zw, CHASE_P) {
                Some((d, n)) => {
                    *w = Some(d);
                    u.woorden_goed += 1;
                    u.bits_gecorrigeerd += n;
                }
                None => u.woorden_fout += 1,
            }
        }
        self.fase(&woorden, Fase::A, fiw, &mut u);
        u
    }

    /// Groepen waarvan het verwachte frame voorbij is, vergeten (het groepsbericht is gemist).
    fn verloop_groepen(&mut self, fiw: Fiw) {
        let nu = u32::from(fiw.cyclus) * 128 + u32::from(fiw.frame);
        for g in &mut self.groepen {
            if let Some(doel) = g.doel {
                let verschil = (nu + FRAMES_PER_UUR - doel % FRAMES_PER_UUR) % FRAMES_PER_UUR;
                if (1..FRAMES_PER_UUR / 2).contains(&verschil) {
                    *g = Groep::default();
                }
            }
        }
    }

    fn fase(&mut self, w: &[Option<u32>; WOORDEN], fase: Fase, fiw: Fiw, u: &mut FrameUitslag) {
        let Some(biw) = w[0] else {
            u.berichten_kapot += 1;
            return;
        };
        if biw == 0 || biw == 0x1F_FFFF {
            return; // leeg frame
        }
        let voffset = ((biw >> 10) & 0x3F) as usize;
        let aoffset = ((biw >> 8) & 0x03) as usize + 1;
        if voffset < aoffset || voffset + (voffset - aoffset) > WOORDEN {
            return;
        }
        for i in aoffset..voffset {
            let j = voffset + i - aoffset; // vector bij adres i
            let Some(aw) = w[i] else {
                u.berichten_kapot += 1;
                continue;
            };
            if aw == 0 || aw == 0x1F_FFFF || aw < 0x8000 {
                continue;
            }
            let capcode = aw - 0x8000;
            let lang = !(0x8001..=0x1E_0000).contains(&aw);
            let Some(viw) = w[j] else {
                u.berichten_kapot += 1;
                continue;
            };
            let soort = (viw >> 4) & 7;
            u.velden.push((
                i,
                j,
                soort,
                ((viw >> 7) & 0x7F) as i32,
                ((viw >> 7) & 0x7F) as i32 + ((viw >> 14) & 0x7F) as i32 - 1,
            ));
            if soort == 1 {
                self.korte_instructie(capcode, viw, fiw);
                continue;
            }
            let mw1 = ((viw >> 7) & 0x7F) as i32;
            let lengte = ((viw >> 14) & 0x7F) as i32;
            let mw2 = mw1 + lengte - 1;
            if mw1 == 0 && mw2 == 0 {
                continue;
            }
            let basis = |fragment, soort, capcodes, tekst| Bericht {
                bron_tijd: None,
                snelheid: Snelheid::B1600F2,
                fase,
                fragment,
                cyclus: fiw.cyclus,
                frame: fiw.frame,
                capcodes,
                soort,
                tekst,
            };
            let r = match soort {
                0 | 5 => alfanumeriek(w, mw1, mw2).map(|(frag, tekst)| {
                    let caps = self.capcodes(capcode);
                    basis(frag, BerichtType::Alfanumeriek, caps, tekst)
                }),
                3 | 4 | 7 => numeriek(w, j, soort, lang).map(|t| {
                    basis(
                        Fragment::Compleet,
                        BerichtType::Numeriek,
                        vec![Capcode(capcode)],
                        t,
                    )
                }),
                2 => toon(w, j, lang).map(|t| {
                    basis(
                        Fragment::Compleet,
                        BerichtType::Toon,
                        vec![Capcode(capcode)],
                        t,
                    )
                }),
                _ => onbekend(w, mw1, mw2).map(|t| {
                    basis(
                        Fragment::Compleet,
                        BerichtType::Onbekend("UNK".into()),
                        vec![Capcode(capcode)],
                        t,
                    )
                }),
            };
            match r {
                Uitkomst::Ok(b) => u.berichten.push(b),
                Uitkomst::Kapot => u.berichten_kapot += 1,
                Uitkomst::Ongeldig => {}
            }
        }
    }

    /// Korte instructie: capcode hoort bij een groep; het groepsbericht volgt in het aangewezen frame.
    fn korte_instructie(&mut self, capcode: u32, viw: u32, fiw: Fiw) {
        let frame = (viw >> 10) & 0x7F;
        let groep = ((viw >> 17) & 0x7F) as usize;
        let Some(g) = self.groepen.get_mut(groep) else {
            return;
        };
        if g.capcodes.len() < 999 {
            g.capcodes.push(Capcode(capcode));
        }
        let cyclus = if frame > u32::from(fiw.frame) {
            u32::from(fiw.cyclus)
        } else {
            (u32::from(fiw.cyclus) + 1) % 15
        };
        g.doel = Some(cyclus * 128 + frame);
    }

    /// Capcodes voor een bericht: bij een groepscapcode de groep zelf plus de leden (zoals multimon-ng).
    fn capcodes(&mut self, capcode: u32) -> Vec<Capcode> {
        let mut caps = vec![Capcode(capcode)];
        if (GROEP_MIN..=GROEP_MAX).contains(&capcode) {
            let g = std::mem::take(&mut self.groepen[(capcode - GROEP_MIN) as usize]);
            caps.extend(g.capcodes);
        }
        caps
    }
}

enum Uitkomst<T> {
    Ok(T),
    /// Een benodigd woord was niet te corrigeren.
    Kapot,
    /// Velden kloppen niet (buiten het frame).
    Ongeldig,
}

impl<T> Uitkomst<T> {
    fn map<U>(self, f: impl FnOnce(T) -> U) -> Uitkomst<U> {
        match self {
            Uitkomst::Ok(t) => Uitkomst::Ok(f(t)),
            Uitkomst::Kapot => Uitkomst::Kapot,
            Uitkomst::Ongeldig => Uitkomst::Ongeldig,
        }
    }
}

/// Woorden `a..=b` (allemaal binnen het frame en goed), anders Kapot/Ongeldig.
fn woorden(w: &[Option<u32>; WOORDEN], a: i32, b: i32) -> Result<Vec<u32>, bool> {
    if a < 0 || b >= WOORDEN as i32 {
        return Err(false);
    }
    (a..=b)
        .map(|i| w[i as usize].ok_or(true))
        .collect::<Result<Vec<_>, _>>()
}

fn uitkomst<T>(r: Result<T, bool>) -> Uitkomst<T> {
    match r {
        Ok(t) => Uitkomst::Ok(t),
        Err(true) => Uitkomst::Kapot,
        Err(false) => Uitkomst::Ongeldig,
    }
}

/// Alfanumeriek: woord `mw1` is de kop (fragmentvlaggen), daarna 3 tekens van 7 bits per woord.
fn alfanumeriek(w: &[Option<u32>; WOORDEN], mw1: i32, mw2: i32) -> Uitkomst<(Fragment, String)> {
    if mw1 >= WOORDEN as i32 || mw2 >= WOORDEN as i32 {
        return Uitkomst::Ongeldig;
    }
    let kop = match uitkomst(woorden(w, mw1, mw1)) {
        Uitkomst::Ok(v) => v[0],
        Uitkomst::Kapot => return Uitkomst::Kapot,
        Uitkomst::Ongeldig => return Uitkomst::Ongeldig,
    };
    let frag = (kop >> 11) & 3;
    let vervolg = (kop >> 10) & 1;
    let fragment = match (vervolg, frag) {
        (1, _) => Fragment::Fragment,
        (0, 3) => Fragment::Compleet,
        _ => Fragment::Vervolg,
    };
    let tekstwoorden = if mw2 > mw1 {
        match uitkomst(woorden(w, mw1 + 1, mw2)) {
            Uitkomst::Ok(v) => v,
            Uitkomst::Kapot => return Uitkomst::Kapot,
            Uitkomst::Ongeldig => return Uitkomst::Ongeldig,
        }
    } else {
        Vec::new()
    };
    let mut tekst = String::new();
    for (k, dw) in tekstwoorden.iter().enumerate() {
        // Het eerste teken van een compleet bericht is geen tekst (zoals multimon-ng).
        let eerste = if k > 0 || frag != 3 { 0 } else { 1 };
        for t in eerste..3 {
            let ch = ((dw >> (7 * t)) & 0x7F) as u8;
            if ch != 0x03 {
                tekst.push(ch as char);
            }
        }
    }
    Uitkomst::Ok((fragment, tekst))
}

const BCD: &[u8; 16] = b"0123456789 U -][";

fn numeriek(w: &[Option<u32>; WOORDEN], j: usize, soort: u32, lang: bool) -> Uitkomst<String> {
    let Some(viw) = w[j] else {
        return Uitkomst::Kapot;
    };
    let mut w1 = ((viw >> 7) & 0x7F) as i32;
    let mut w2 = ((viw >> 14) & 0x07) as i32 + w1;
    if w1 >= WOORDEN as i32 || w2 >= WOORDEN as i32 || (lang && j + 1 >= WOORDEN) {
        return Uitkomst::Ongeldig;
    }
    let eerste = if lang { j as i32 + 1 } else { w1 };
    if !lang {
        w1 += 1;
        w2 += 1;
    }
    // Woorden die gelezen worden: `eerste`, daarna w1..w2-1 (zie de lus).
    let mut nodig = vec![eerste];
    nodig.extend(w1..w2);
    let mut vals = Vec::with_capacity(nodig.len());
    for i in nodig {
        if i < 0 || i >= WOORDEN as i32 {
            return Uitkomst::Ongeldig;
        }
        match w[i as usize] {
            Some(v) => vals.push(v),
            None => return Uitkomst::Kapot,
        }
    }
    let mut tekst = String::new();
    let mut teller = 4 + if soort == 7 { 10 } else { 2 };
    let mut cijfer = 0u32;
    let mut volgende = vals.into_iter();
    let mut dw = volgende.next().unwrap_or(0);
    for i in w1..=w2 {
        for _ in 0..21 {
            cijfer = (cijfer >> 1) & 0x0F;
            if dw & 1 == 1 {
                cijfer ^= 0x08;
            }
            dw >>= 1;
            teller -= 1;
            if teller == 0 {
                if cijfer != 0x0C {
                    tekst.push(BCD[cijfer as usize] as char);
                }
                teller = 4;
            }
        }
        if i < w2 {
            dw = volgende.next().unwrap_or(0);
        }
    }
    Uitkomst::Ok(tekst)
}

fn toon(w: &[Option<u32>; WOORDEN], j: usize, lang: bool) -> Uitkomst<String> {
    if lang && j + 1 >= WOORDEN {
        return Uitkomst::Ongeldig;
    }
    let Some(viw) = w[j] else {
        return Uitkomst::Kapot;
    };
    let mut tekst = String::new();
    if (viw >> 7) & 0x03 == 0 {
        for i in (9..=17).step_by(4) {
            tekst.push(BCD[((viw >> i) & 0xF) as usize] as char);
        }
        if lang {
            let Some(w2) = w[j + 1] else {
                return Uitkomst::Kapot;
            };
            for i in (0..=16).step_by(4) {
                tekst.push(BCD[((w2 >> i) & 0xF) as usize] as char);
            }
        }
    }
    Uitkomst::Ok(tekst)
}

fn onbekend(w: &[Option<u32>; WOORDEN], mw1: i32, mw2: i32) -> Uitkomst<String> {
    if mw1 >= WOORDEN as i32 || mw2 >= WOORDEN as i32 {
        return Uitkomst::Ongeldig;
    }
    uitkomst(woorden(w, mw1, mw2.max(mw1))).map(|v| {
        v.iter()
            .map(|x| format!("{x:08x}"))
            .collect::<Vec<_>>()
            .join(" ")
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Testframe opbouwen (alleen in het geheugen): FIW + 88 datawoorden → NA_SYNC1 zachte symbolen.
    pub(crate) fn frame_symbolen(cyclus: u32, frame: u32, data: &[u32; WOORDEN]) -> Vec<f32> {
        let mut fiw = (cyclus << 4) | (frame << 8);
        let som = (0..5).map(|i| (fiw >> (4 * i)) & 0xF).sum::<u32>() + ((fiw >> 20) & 1);
        fiw |= (0xF - (som & 0xF)) & 0xF; // checksum in de laagste nibble
        let fiw_ruw = bch::codeer_lucht(fiw);
        let mut s = vec![0.0f32; NA_SYNC1];
        for (i, v) in s.iter_mut().enumerate().take(FIW_START) {
            *v = if i % 2 == 0 { 1.0 } else { -1.0 };
        }
        for k in 0..32 {
            s[FIW_START + k] = if fiw_ruw >> k & 1 == 1 { 1.0 } else { -1.0 };
        }
        for (k, v) in s.iter_mut().enumerate().take(DATA_START).skip(FIW_START + 32) {
            *v = if k % 2 == 0 { 1.0 } else { -1.0 };
        }
        let ruw: Vec<u32> = data.iter().map(|&d| bch::codeer_lucht(d)).collect();
        for c in 0..DATA_BITS {
            let idx = ((c >> 5) & !7) | (c & 7);
            let bit = ruw[idx] >> ((c >> 3) & 31) & 1;
            s[DATA_START + c] = if bit == 1 { 1.0 } else { -1.0 };
        }
        s
    }

    /// Fase met één alfanumeriek bericht aan `capcode` (kort adres), tekst `tekst`.
    pub(crate) fn aln_fase(capcode: u32, tekst: &str) -> [u32; WOORDEN] {
        let mut w = [0x1F_FFFFu32; WOORDEN];
        // BIW: aoffset = 1 (veld 0), voffset = 2: één adres (woord 1), één vector (woord 2)
        w[0] = 2 << 10;
        w[1] = capcode + 0x8000;
        // tekst: kop + eerste teken overslaan (compleet: frag = 3), 3 tekens per woord
        let mut tekens: Vec<u32> = vec![0x03];
        tekens.extend(tekst.bytes().map(u32::from));
        while !tekens.len().is_multiple_of(3) {
            tekens.push(0x03);
        }
        let mw1 = 3u32;
        w[mw1 as usize] = 3 << 11; // kop: frag = 3, vervolg = 0
        let n = tekens.len() / 3;
        for k in 0..n {
            let t = &tekens[3 * k..3 * k + 3];
            w[mw1 as usize + 1 + k] = t[0] | (t[1] << 7) | (t[2] << 14);
        }
        let lengte = 1 + n as u32;
        w[2] = (5 << 4) | (mw1 << 7) | (lengte << 14);
        w
    }

    #[test]
    fn sync_code_herkent_a_woord_en_marker() {
        let a: u64 = 0x870C;
        let v = (a << 48) | (u64::from(SYNC_MARKER) << 16) | (!a & 0xFFFF);
        assert_eq!(sync_code(v), Some(0x870C));
        assert_eq!(sync_code(v ^ 0b101 << 20), Some(0x870C)); // 2 fouten in de marker
        assert_eq!(sync_code(v ^ 0xF << 20), None);
        assert_eq!(snelheid(0x870C), Some(Snelheid::B1600F2));
        assert_eq!(snelheid(0x870C ^ 0b11), Some(Snelheid::B1600F2));
    }

    #[test]
    fn deinterleave_is_kolomsgewijs() {
        let mut bits = vec![false; DATA_BITS];
        bits[0] = true; // bit 0 van woord 0
        bits[9] = true; // bit 1 van woord 1
        bits[256 + 7] = true; // bit 0 van woord 15 (blok 1)
        let w = deinterleave(&bits);
        assert_eq!(w[0], 1);
        assert_eq!(w[1], 2);
        assert_eq!(w[15], 1);
    }

    #[test]
    fn alfanumeriek_bericht_komt_terug() {
        let mut f = Framelaag::new();
        let s = frame_symbolen(6, 85, &aln_fase(1_234_567, "Proefmelding 123"));
        let u = f.verwerk(0x870C, &s);
        assert_eq!(u.fiw.map(|x| (x.cyclus, x.frame)), Some((6, 85)));
        assert_eq!(u.woorden_fout, 0);
        assert_eq!(u.berichten.len(), 1);
        let b = &u.berichten[0];
        assert_eq!(b.tekst, "Proefmelding 123");
        assert_eq!(b.capcodes, vec![Capcode(1_234_567)]);
        assert_eq!(b.fragment, Fragment::Compleet);
        assert_eq!(b.soort, BerichtType::Alfanumeriek);
    }

    #[test]
    fn twee_fouten_per_woord_worden_hersteld_drie_niet_altijd() {
        let mut f = Framelaag::new();
        let mut s = frame_symbolen(1, 2, &aln_fase(42, "abc"));
        // in elk woord 2 bitfouten: bits c en c+8 horen bij hetzelfde woord
        for blok in 0..11 {
            for kol in 0..8 {
                let c = blok * 256 + kol;
                s[DATA_START + c] = -s[DATA_START + c];
                s[DATA_START + c + 8 * 5] = -s[DATA_START + c + 8 * 5];
            }
        }
        let u = f.verwerk(0x870C, &s);
        assert_eq!(u.woorden_fout, 0);
        assert_eq!(u.bits_gecorrigeerd, 2 * 88);
        assert_eq!(u.berichten[0].tekst, "abc");
    }

    #[test]
    fn kapot_woord_kost_alleen_dat_bericht() {
        let mut f = Framelaag::new();
        let mut s = frame_symbolen(1, 2, &aln_fase(42, "abc"));
        // woord 3 (kop) onherstelbaar: 6 bits verspreid omzetten (ook voorbij Chase-II op gelijke LLR's)
        for k in [5, 9, 13, 17, 21, 25] {
            let c = 3 + 8 * k; // blok 0, kolom 3
            s[DATA_START + c] = -s[DATA_START + c];
        }
        let u = f.verwerk(0x870C, &s);
        assert!(u.berichten.is_empty() || u.berichten[0].tekst != "abc");
    }

    #[test]
    fn groepsbericht_krijgt_de_leden() {
        let mut f = Framelaag::new();
        // frame 10: twee korte instructies (groep 3, bericht in frame 11)
        let mut w = [0x1F_FFFFu32; WOORDEN];
        w[0] = 3 << 10; // aoffset 1, voffset 3: adressen 1-2, vectoren 3-4
        w[1] = 111 + 0x8000;
        w[2] = 222 + 0x8000;
        for v in [3, 4] {
            w[v] = (1 << 4) | (11 << 10) | (3 << 17);
        }
        let u = f.verwerk(0x870C, &frame_symbolen(0, 10, &w));
        assert!(u.berichten.is_empty());
        // frame 11: bericht aan groepscapcode 2029568 + 3
        let u = f.verwerk(
            0x870C,
            &frame_symbolen(0, 11, &aln_fase(GROEP_MIN + 3, "x")),
        );
        let caps: Vec<u32> = u.berichten[0].capcodes.iter().map(|c| c.0).collect();
        assert_eq!(caps, vec![GROEP_MIN + 3, 111, 222]);
    }

    #[test]
    fn gemiste_groep_verloopt() {
        let mut f = Framelaag::new();
        let mut w = [0x1F_FFFFu32; WOORDEN];
        w[0] = 2 << 10;
        w[1] = 111 + 0x8000;
        w[2] = (1 << 4) | (11 << 10) | (3 << 17);
        f.verwerk(0x870C, &frame_symbolen(0, 10, &w));
        // frame 12 zonder bericht: groep verloopt; daarna in frame 13 geen leden meer
        f.verwerk(0x870C, &frame_symbolen(0, 12, &[0u32; WOORDEN]));
        let u = f.verwerk(
            0x870C,
            &frame_symbolen(0, 13, &aln_fase(GROEP_MIN + 3, "x")),
        );
        assert_eq!(u.berichten[0].capcodes, vec![Capcode(GROEP_MIN + 3)]);
    }

    #[test]
    fn andere_modus_wordt_overgeslagen() {
        let mut f = Framelaag::new();
        let u = f.verwerk(0xB068, &frame_symbolen(0, 1, &aln_fase(1, "a")));
        assert_eq!(u.snelheid, Some(Snelheid::B1600F4));
        assert!(u.fiw.is_none() && u.berichten.is_empty());
    }
}
