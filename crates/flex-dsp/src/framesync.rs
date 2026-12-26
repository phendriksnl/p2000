//! Symboolklok uit de FLEX-sync: zoekt in de basisband-IQ (25,6 kS/s, 16 samples per symbool) naar sync 1 op
//! alle 16 deelsymboolposities, kiest de beste en leest daarna de [`NA_SYNC1`] symbolen van het frame op die
//! positie. Binnen een frame (1,875 s) is drift verwaarloosbaar, dus klokherstel per frame volstaat.
//!
//! Per frame komen de **zachte symbolen** mee (Hz na een matched filter; positief = bit 1 in de data): de
//! invoer voor [`flex::frame::Framelaag`], en later voor de ML-demodulator en zachte BCH.

use crate::C32;
use crate::fm::Discriminator;
use flex::frame::{NA_SYNC1, sync_code};
use std::f32::consts::TAU;

const SPS: usize = 16;
/// Geschiedenis van matched-filteruitgangen: genoeg voor 64 sync-symbolen plus marge.
const HIST: usize = 2048;

/// Eén frame, klaar voor de framelaag.
#[derive(Debug, Clone)]
pub struct RuweFrame {
    /// A-woord uit de sync.
    pub code: u16,
    /// Sync werd met omgekeerde polariteit gevonden (dan zijn de symbolen al omgedraaid).
    pub omgekeerd: bool,
    /// Samplenummer (IQ, sinds de start) van het laatste sync-symbool.
    pub sample: u64,
    /// Gekozen deelsymboolpositie (0..16).
    pub fase: u8,
    /// [`NA_SYNC1`] zachte symbolen in Hz; positief = bit 1 (datapolariteit).
    pub zacht: Vec<f32>,
    /// Gemiddelde |zacht| (Hz) over de sync: maat voor de zwaai.
    pub niveau: f32,
}

#[derive(Debug, Clone)]
enum Toestand {
    Zoeken,
    /// Sync gezien; nog tot `tot` kandidaten op andere posities verzamelen.
    Kiezen {
        tot: u64,
        kandidaten: Vec<(u64, u16, bool, f32)>,
    },
    Lezen {
        volgende: u64,
        frame: RuweFrame,
    },
}

pub struct FrameZoeker {
    disc: Discriminator,
    freq: Vec<f32>,
    mf_ring: [f32; SPS],
    mf_som: f32,
    hist: Vec<f32>,
    n: u64,
    reg: [u64; SPS],
    toestand: Toestand,
    schaal: f32,
}

impl Default for FrameZoeker {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameZoeker {
    pub fn new() -> Self {
        Self {
            disc: Discriminator::new(),
            freq: Vec::new(),
            mf_ring: [0.0; SPS],
            mf_som: 0.0,
            hist: vec![0.0; HIST],
            n: 0,
            reg: [0; SPS],
            toestand: Toestand::Zoeken,
            schaal: crate::IQ_FS as f32 / TAU,
        }
    }

    fn h(&self, n: u64) -> f32 {
        self.hist[(n as usize) & (HIST - 1)]
    }

    /// Score van een kandidaat: gemiddelde |m| over de 64 sync-symbolen.
    fn score(&self, n: u64) -> f32 {
        (0..64u64)
            .filter(|k| n >= SPS as u64 * k)
            .map(|k| self.h(n - SPS as u64 * k).abs())
            .sum::<f32>()
            / 64.0
    }

    /// Verwerk basisband-IQ; complete frames komen in `uit`.
    pub fn verwerk(&mut self, iq: &[C32], uit: &mut Vec<RuweFrame>) {
        self.freq.clear();
        self.disc.verwerk(iq, &mut self.freq);
        for k in 0..self.freq.len() {
            let f = self.freq[k] * self.schaal;
            // matched filter voor NRZ: lopend gemiddelde over één symbool
            let i = (self.n as usize) % SPS;
            self.mf_som += f - self.mf_ring[i];
            self.mf_ring[i] = f;
            let m = self.mf_som / SPS as f32;
            let n = self.n;
            self.hist[(n as usize) & (HIST - 1)] = m;
            self.n += 1;
            self.stap(n, m, uit);
        }
    }

    fn stap(&mut self, n: u64, m: f32, uit: &mut Vec<RuweFrame>) {
        let p = (n as usize) % SPS;
        // sync-polariteit: lage frequentie = 1
        self.reg[p] = (self.reg[p] << 1) | u64::from(m < 0.0);
        let gevonden = if matches!(self.toestand, Toestand::Lezen { .. }) {
            None
        } else if let Some(c) = sync_code(self.reg[p]) {
            Some((n, c, false, self.score(n)))
        } else {
            sync_code(!self.reg[p]).map(|c| (n, c, true, self.score(n)))
        };
        match &mut self.toestand {
            Toestand::Zoeken => {
                if let Some(k) = gevonden {
                    self.toestand = Toestand::Kiezen {
                        tot: n + SPS as u64,
                        kandidaten: vec![k],
                    };
                }
            }
            Toestand::Kiezen { tot, kandidaten } => {
                if let Some(k) = gevonden {
                    kandidaten.push(k);
                }
                if n >= *tot {
                    let (ns, code, om, niveau) = kandidaten
                        .iter()
                        .copied()
                        .max_by(|a, b| a.3.total_cmp(&b.3))
                        .expect("minstens één kandidaat");
                    self.toestand = Toestand::Lezen {
                        volgende: ns + SPS as u64,
                        frame: RuweFrame {
                            code,
                            omgekeerd: om,
                            sample: ns,
                            fase: (ns % SPS as u64) as u8,
                            zacht: Vec::with_capacity(NA_SYNC1),
                            niveau,
                        },
                    };
                    self.lees(n, uit);
                }
            }
            Toestand::Lezen { .. } => self.lees(n, uit),
        }
    }

    fn lees(&mut self, n: u64, uit: &mut Vec<RuweFrame>) {
        let hist = &self.hist;
        let Toestand::Lezen { volgende, frame } = &mut self.toestand else {
            return;
        };
        while *volgende <= n && frame.zacht.len() < NA_SYNC1 {
            let m = hist[(*volgende as usize) & (HIST - 1)];
            frame.zacht.push(if frame.omgekeerd { -m } else { m });
            *volgende += SPS as u64;
        }
        if frame.zacht.len() == NA_SYNC1 {
            let Toestand::Lezen { frame, .. } =
                std::mem::replace(&mut self.toestand, Toestand::Zoeken)
            else {
                unreachable!()
            };
            uit.push(frame);
            self.reg = [0; SPS];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flex::bch;
    use flex::frame::{DATA_BITS, DATA_START, FIW_START, Framelaag};

    /// Frame als symboolreeks (±1, positief = hoge frequentie) inclusief sync 1, alleen in het geheugen.
    fn frame_symbolen(code: u16, cyclus: u32, frame: u32, woorden: &[u32; 88]) -> Vec<f32> {
        let mut s = Vec::new();
        // bitsync + sync 1 (sync-polariteit: 1 = lage frequentie)
        for i in 0..64 {
            s.push(if i % 2 == 0 { 1.0 } else { -1.0 });
        }
        let sync: u64 = (u64::from(code) << 48)
            | (u64::from(flex::decoder::SYNC_MARKER) << 16)
            | u64::from(!code);
        for k in (0..64).rev() {
            s.push(if sync >> k & 1 == 1 { -1.0 } else { 1.0 });
        }
        let mut na = vec![0.0f32; NA_SYNC1];
        for (i, v) in na.iter_mut().enumerate().take(DATA_START) {
            *v = if i % 2 == 0 { 1.0 } else { -1.0 };
        }
        let mut fiw = (cyclus << 4) | (frame << 8);
        let som = (0..5).map(|i| (fiw >> (4 * i)) & 0xF).sum::<u32>() + ((fiw >> 20) & 1);
        fiw |= (0xF - (som & 0xF)) & 0xF;
        let fr = bch::codeer_lucht(fiw);
        for k in 0..32 {
            na[FIW_START + k] = if fr >> k & 1 == 1 { 1.0 } else { -1.0 };
        }
        let ruw: Vec<u32> = woorden.iter().map(|&d| bch::codeer_lucht(d)).collect();
        for c in 0..DATA_BITS {
            let idx = ((c >> 5) & !7) | (c & 7);
            na[DATA_START + c] = if ruw[idx] >> ((c >> 3) & 31) & 1 == 1 {
                1.0
            } else {
                -1.0
            };
        }
        s.extend(na);
        s
    }

    /// Symbolen → FSK-basisband op 25,6 kS/s (±4,8 kHz), met een vertraging in samples en ruis.
    fn fsk(sym: &[f32], vertraging: usize, ruis: f32) -> Vec<C32> {
        let mut fase = 0.0f32;
        let mut st = 1u64;
        let mut uit = vec![C32::new(0.01, 0.0); vertraging];
        for &s in sym {
            for _ in 0..SPS {
                fase += TAU * 4800.0 * s / crate::IQ_FS as f32;
                st = st.wrapping_mul(6364136223846793005).wrapping_add(1);
                let r1 = ((st >> 33) % 1000) as f32 / 1000.0 - 0.5;
                let r2 = ((st >> 13) % 1000) as f32 / 1000.0 - 0.5;
                uit.push(C32::new(fase.cos() + ruis * r1, fase.sin() + ruis * r2));
            }
        }
        uit
    }

    fn aln(capcode: u32, tekst: &str) -> [u32; 88] {
        let mut w = [0x1F_FFFFu32; 88];
        w[0] = 2 << 10;
        w[1] = capcode + 0x8000;
        let mut t: Vec<u32> = vec![3];
        t.extend(tekst.bytes().map(u32::from));
        while !t.len().is_multiple_of(3) {
            t.push(3);
        }
        w[3] = 3 << 11;
        for k in 0..t.len() / 3 {
            w[4 + k] = t[3 * k] | (t[3 * k + 1] << 7) | (t[3 * k + 2] << 14);
        }
        w[2] = (5 << 4) | (3 << 7) | ((1 + t.len() as u32 / 3) << 14);
        w
    }

    #[test]
    fn vindt_frame_op_elke_deelsymboolpositie() {
        for vertraging in [0, 5, 11] {
            let mut sym = frame_symbolen(0x870C, 6, 85, &aln(1_234_567, "Proef"));
            sym.extend(frame_symbolen(0x870C, 6, 86, &aln(7_654_321, "Twee")));
            let iq = fsk(&sym, vertraging, 0.3);
            let mut z = FrameZoeker::new();
            let mut frames = Vec::new();
            for brok in iq.chunks(1000) {
                z.verwerk(brok, &mut frames);
            }
            assert_eq!(frames.len(), 2, "vertraging {vertraging}");
            let mut laag = Framelaag::new();
            let u = laag.verwerk(frames[0].code, &frames[0].zacht);
            assert_eq!(u.woorden_fout, 0);
            assert_eq!(u.berichten[0].tekst, "Proef");
            let u = laag.verwerk(frames[1].code, &frames[1].zacht);
            assert_eq!(u.berichten[0].tekst, "Twee");
            assert_eq!(u.fiw.map(|f| f.frame), Some(86));
            assert!(frames[0].niveau > 3000.0, "niveau {}", frames[0].niveau);
        }
    }

    #[test]
    fn omgekeerde_polariteit_wordt_herkend() {
        let sym: Vec<f32> = frame_symbolen(0x870C, 1, 2, &aln(42, "abc"))
            .into_iter()
            .map(|s| -s)
            .collect();
        let mut z = FrameZoeker::new();
        let mut frames = Vec::new();
        z.verwerk(&fsk(&sym, 3, 0.0), &mut frames);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].omgekeerd);
        let u = Framelaag::new().verwerk(frames[0].code, &frames[0].zacht);
        assert_eq!(u.berichten[0].tekst, "abc");
    }
}
