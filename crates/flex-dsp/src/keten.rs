//! De ontvangstketen: cu8-bytes → mixen → twee decimatiestappen → basisband-IQ (25,6 kS/s)
//! → FM-discriminator → audiofilter → 22 050 Hz s16 (voor multimon-ng).
//!
//! ```text
//! cu8 @ fs_in ─ mixer(-verschuiving) ─ dec1 ─ dec2 ──► IQ @ 25 600 (16 samples/symbool bij 1600 bd)
//!                                                 └─ discriminator ─ LDF 5 kHz ─ lineair ──► audio @ 22 050
//! ```

use crate::C32;
use crate::fir::{Decimator, FirReeel, laagdoorlaat, taps_voor};
use crate::fm::Discriminator;
use crate::mixer::Mixer;
use crate::resample::Lineair;
use std::f32::consts::PI;

/// Samplerate van de basisband-IQ: 16 samples per symbool bij 1600 baud, 8 bij 3200.
pub const IQ_FS: u32 = 25_600;
/// Samplerate van de audio die `multimon-ng -t raw` verwacht.
pub const AUDIO_FS: u32 = 22_050;

/// Doorlaatband van de kanaalfilters (±). FLEX: ±4,8 kHz zwaai + modulatie + frequentiefout.
const DOORLAAT_HZ: f32 = 10_000.0;
/// Bovengrens van het audiofilter na de discriminator.
const AUDIO_HZ: f32 = 5_000.0;

#[derive(Debug, Clone, Copy)]
pub struct Instelling {
    /// Samplerate van de RTL-SDR (veelvoud van [`IQ_FS`], bijv. 1 024 000).
    pub fs_in: u32,
    /// Waar het P2000-signaal ligt ten opzichte van de afstemfrequentie (Hz), bijv. +25 000 als je op
    /// 169,625 MHz afstemt.
    pub verschuiving_hz: f64,
}

/// Statistiek over de verwerkte invoer sinds de vorige [`Ontvanger::neem_statistiek`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Statistiek {
    /// Aantal ingelezen u8-paren.
    pub samples_in: u64,
    /// Aantal u8-waarden op 0 of 255 (oversturing).
    pub clips: u64,
    /// Som van |iq|² na de kanaalfilters, en het aantal.
    pub vermogen_som: f64,
    pub samples_iq: u64,
}

impl Statistiek {
    /// Gemiddeld vermogen in het kanaal (dBFS; 0 dBFS = volle schaal van de u8-invoer).
    pub fn vermogen_dbfs(&self) -> f64 {
        if self.samples_iq == 0 {
            return f64::NEG_INFINITY;
        }
        10.0 * (self.vermogen_som / self.samples_iq as f64)
            .max(1e-20)
            .log10()
    }

    /// Fractie van de u8-waarden die tegen de rand zitten.
    pub fn clip_fractie(&self) -> f64 {
        if self.samples_in == 0 {
            0.0
        } else {
            self.clips as f64 / (2 * self.samples_in) as f64
        }
    }
}

/// Uitvoer van één aanroep van [`Ontvanger::verwerk_cu8`].
pub struct Blok<'a> {
    pub iq: &'a [C32],
    pub audio: &'a [i16],
}

pub struct Ontvanger {
    mixer: Mixer,
    dec1: Decimator,
    dec2: Decimator,
    disc: Discriminator,
    audio_ldf: FirReeel,
    herbem: Lineair,
    rest: Option<u8>,
    // werkbuffers
    ruw: Vec<C32>,
    tussen: Vec<C32>,
    iq: Vec<C32>,
    freq: Vec<f32>,
    audio_f: Vec<f32>,
    audio: Vec<i16>,
    stat: Statistiek,
}

/// Verdeel de totale decimatie over twee stappen; de tweede (scherpe) stap blijft klein.
fn verdeel(factor: u32) -> (u32, u32) {
    if factor <= 10 {
        return (1, factor);
    }
    for d2 in [5, 4, 8, 6, 10, 3, 2] {
        if factor.is_multiple_of(d2) {
            return (factor / d2, d2);
        }
    }
    (factor, 1)
}

impl Ontvanger {
    pub fn new(inst: Instelling) -> Result<Self, String> {
        if inst.fs_in == 0 || !inst.fs_in.is_multiple_of(IQ_FS) {
            return Err(format!(
                "samplerate {} is geen veelvoud van {IQ_FS} (gebruik bijv. 1024000 of 2048000)",
                inst.fs_in
            ));
        }
        if inst.verschuiving_hz.abs() as f32 + DOORLAAT_HZ > inst.fs_in as f32 / 2.0 {
            return Err(format!(
                "verschuiving {} Hz valt buiten de band van {} S/s",
                inst.verschuiving_hz, inst.fs_in
            ));
        }
        let (d1, d2) = verdeel(inst.fs_in / IQ_FS);
        let fs_in = inst.fs_in as f32;
        let fs_tussen = fs_in / d1 as f32;
        // Stap 1: grof; alles boven fs_tussen - doorlaat zou in de doorlaatband vouwen.
        let dec1 = if d1 > 1 {
            let overgang = fs_tussen - 2.0 * DOORLAAT_HZ;
            let h = laagdoorlaat(taps_voor(fs_in, overgang), fs_tussen / 2.0 / fs_in);
            Decimator::new(h, d1 as usize)
        } else {
            Decimator::new(vec![1.0], 1)
        };
        // Stap 2: scherp, naar 25,6 kS/s; overgang van de doorlaat tot IQ_FS - doorlaat.
        let overgang = IQ_FS as f32 - 2.0 * DOORLAAT_HZ;
        let h2 = laagdoorlaat(
            taps_voor(fs_tussen, overgang),
            IQ_FS as f32 / 2.0 / fs_tussen,
        );
        let dec2 = Decimator::new(h2, d2 as usize);
        let ldf = laagdoorlaat(taps_voor(IQ_FS as f32, 2_000.0), AUDIO_HZ / IQ_FS as f32);
        Ok(Self {
            mixer: Mixer::new(inst.verschuiving_hz, inst.fs_in as f64),
            dec1,
            dec2,
            disc: Discriminator::new(),
            audio_ldf: FirReeel::new(ldf),
            herbem: Lineair::new(IQ_FS as f64, AUDIO_FS as f64),
            rest: None,
            ruw: Vec::new(),
            tussen: Vec::new(),
            iq: Vec::new(),
            freq: Vec::new(),
            audio_f: Vec::new(),
            audio: Vec::new(),
            stat: Statistiek::default(),
        })
    }

    /// Geef de statistiek sinds de vorige aanroep en begin opnieuw.
    pub fn neem_statistiek(&mut self) -> Statistiek {
        std::mem::take(&mut self.stat)
    }

    /// Verwerk ruwe RTL-SDR-bytes (I,Q,I,Q,… als u8; een losse byte op het eind wordt bewaard).
    pub fn verwerk_cu8(&mut self, bytes: &[u8]) -> Blok<'_> {
        self.ruw.clear();
        let mut bytes = bytes;
        if let Some(i) = self.rest.take() {
            if let Some((&q, r)) = bytes.split_first() {
                self.ruw.push(naar_c32(i, q, &mut self.stat.clips));
                bytes = r;
            } else {
                self.rest = Some(i);
            }
        }
        let (paren, los) = bytes.as_chunks::<2>();
        if let [los] = los {
            self.rest = Some(*los);
        }
        for p in paren {
            self.ruw.push(naar_c32(p[0], p[1], &mut self.stat.clips));
        }
        self.stat.samples_in += self.ruw.len() as u64;
        self.mixer.verwerk(&mut self.ruw);
        self.verwerk_basisband()
    }

    fn verwerk_basisband(&mut self) -> Blok<'_> {
        self.tussen.clear();
        self.iq.clear();
        self.freq.clear();
        self.audio_f.clear();
        self.audio.clear();
        self.dec1.verwerk(&self.ruw, &mut self.tussen);
        self.dec2.verwerk(&self.tussen, &mut self.iq);
        for z in &self.iq {
            self.stat.vermogen_som += z.norm_sqr() as f64;
        }
        self.stat.samples_iq += self.iq.len() as u64;
        self.disc.verwerk(&self.iq, &mut self.freq);
        for &w in &self.freq {
            let y = self.audio_ldf.stap(w);
            self.herbem.stap(y, &mut self.audio_f);
        }
        // Zelfde schaal als `rtl_fm -M fm` op 22 050 Hz: Δθ(22 050) · 2^14 / π.
        let schaal = IQ_FS as f32 / AUDIO_FS as f32 * 16_384.0 / PI;
        self.audio.extend(
            self.audio_f
                .iter()
                .map(|&w| (w * schaal).clamp(-32_768.0, 32_767.0) as i16),
        );
        Blok {
            iq: &self.iq,
            audio: &self.audio,
        }
    }
}

fn naar_c32(i: u8, q: u8, clips: &mut u64) -> C32 {
    *clips += u64::from(i == 0 || i == 255) + u64::from(q == 0 || q == 255);
    C32::new((i as f32 - 127.5) / 127.5, (q as f32 - 127.5) / 127.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fm::Discriminator;
    use std::f64::consts::TAU;

    const FS: u32 = 1_024_000;
    const VERSCHUIVING: f64 = 25_000.0;

    /// Eenvoudige LCG, zodat de test zonder `rand` deterministisch is.
    fn lcg(s: &mut u64) -> u64 {
        *s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        *s >> 33
    }

    /// 2-FSK (1600 bd, ±4800 Hz) op +25 kHz als cu8, met wat ruis. Alleen in het geheugen.
    fn fsk_cu8(bits: &[u8], amplitude: f64, ruis: f64) -> Vec<u8> {
        let sps = (FS / 1600) as usize;
        let mut fase = 0.0f64;
        let mut s = 42u64;
        let mut uit = Vec::with_capacity(bits.len() * sps * 2);
        for &b in bits {
            let f = VERSCHUIVING + if b == 1 { 4_800.0 } else { -4_800.0 };
            for _ in 0..sps {
                fase = (fase + TAU * f / FS as f64) % TAU;
                let n1 = (lcg(&mut s) % 1000) as f64 / 1000.0 - 0.5;
                let n2 = (lcg(&mut s) % 1000) as f64 / 1000.0 - 0.5;
                let i = 127.5 + 127.5 * (amplitude * fase.cos() + ruis * n1);
                let q = 127.5 + 127.5 * (amplitude * fase.sin() + ruis * n2);
                uit.push(i.round().clamp(0.0, 255.0) as u8);
                uit.push(q.round().clamp(0.0, 255.0) as u8);
            }
        }
        uit
    }

    #[test]
    fn verdeelt_decimatie() {
        assert_eq!(verdeel(40), (8, 5));
        assert_eq!(verdeel(80), (16, 5));
        assert_eq!(verdeel(4), (1, 4));
    }

    #[test]
    fn weigert_vreemde_samplerate() {
        assert!(
            Ontvanger::new(Instelling {
                fs_in: 1_000_000,
                verschuiving_hz: 0.0
            })
            .is_err()
        );
    }

    #[test]
    fn fsk_komt_er_als_dezelfde_bits_uit() {
        let mut s = 7u64;
        let bits: Vec<u8> = (0..400).map(|_| (lcg(&mut s) & 1) as u8).collect();
        let cu8 = fsk_cu8(&bits, 0.5, 0.2);
        let mut o = Ontvanger::new(Instelling {
            fs_in: FS,
            verschuiving_hz: VERSCHUIVING,
        })
        .unwrap();
        let mut iq = Vec::new();
        let mut audio = Vec::new();
        // In brokken met een oneven lengte, zodat de losse byte tussen aanroepen meegaat.
        for brok in cu8.chunks(16_383) {
            let b = o.verwerk_cu8(brok);
            iq.extend_from_slice(b.iq);
            audio.extend_from_slice(b.audio);
        }
        assert_eq!(iq.len(), bits.len() * 16);
        assert!((audio.len() as f64 - bits.len() as f64 * 22_050.0 / 1600.0).abs() < 2.0);

        let mut freq = Vec::new();
        Discriminator::new().verwerk(&iq, &mut freq);
        // Zoek de beste symboolfase en vertraging (groepslooptijd van de filters).
        let mut beste = usize::MAX;
        for fase in 0..16 {
            for vertraging in 0..8 {
                let fouten = (20..bits.len() - 20)
                    .filter(|&k| {
                        let w = freq[(k + vertraging) * 16 + fase];
                        u8::from(w > 0.0) != bits[k]
                    })
                    .count();
                beste = beste.min(fouten);
            }
        }
        assert_eq!(beste, 0, "bitfouten na de keten");

        let st = o.neem_statistiek();
        assert!(
            st.vermogen_dbfs() < 0.0 && st.vermogen_dbfs() > -12.0,
            "{}",
            st.vermogen_dbfs()
        );
        assert_eq!(st.samples_in, (bits.len() * 640) as u64);
    }

    #[test]
    fn audio_heeft_de_schaal_van_rtl_fm() {
        // Constante toon op +4800 Hz naast het kanaalmidden → audio ≈ 4800 · 32768 / 22050 ≈ 7133.
        let bits = vec![1u8; 200];
        let cu8 = fsk_cu8(&bits, 0.5, 0.0);
        let mut o = Ontvanger::new(Instelling {
            fs_in: FS,
            verschuiving_hz: VERSCHUIVING,
        })
        .unwrap();
        let audio = o.verwerk_cu8(&cu8).audio.to_vec();
        let staart = &audio[audio.len() / 2..];
        let gem = staart.iter().map(|&v| v as f64).sum::<f64>() / staart.len() as f64;
        assert!((gem - 7133.0).abs() < 100.0, "gemiddelde audio {gem}");
    }
}
