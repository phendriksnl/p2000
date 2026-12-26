//! FIR-filters: ontwerp (windowed sinc, Blackman) en een decimerend filter voor complexe en reële samples.
//!
//! Vuistregel Blackman: overgangsband ≈ 5,5 / taps (genormaliseerd op fs), demping ≈ 74 dB.

use crate::C32;
use std::f32::consts::PI;

/// Aantal taps (oneven) voor een overgangsband van `overgang_hz` bij `fs`.
pub fn taps_voor(fs: f32, overgang_hz: f32) -> usize {
    let n = (5.5 * fs / overgang_hz).ceil() as usize;
    n.max(3) | 1
}

/// Laagdoorlaatfilter: `kantelpunt` = fc / fs (0..0,5), versterking 1 bij DC.
pub fn laagdoorlaat(taps: usize, kantelpunt: f32) -> Vec<f32> {
    assert!(taps % 2 == 1, "aantal taps moet oneven zijn");
    assert!(kantelpunt > 0.0 && kantelpunt < 0.5);
    let m = (taps - 1) as f32 / 2.0;
    let mut h: Vec<f32> = (0..taps)
        .map(|n| {
            let x = n as f32 - m;
            let sinc = if x == 0.0 {
                2.0 * kantelpunt
            } else {
                (2.0 * PI * kantelpunt * x).sin() / (PI * x)
            };
            let w = 0.42 - 0.5 * (2.0 * PI * n as f32 / (taps - 1) as f32).cos()
                + 0.08 * (4.0 * PI * n as f32 / (taps - 1) as f32).cos();
            sinc * w
        })
        .collect();
    let som: f32 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= som);
    h
}

/// Ringbuffer met verdubbelde opslag: de laatste `n` samples staan altijd aaneengesloten.
#[derive(Debug, Clone)]
struct Ring<T: Copy> {
    buf: Vec<T>,
    pos: usize,
    n: usize,
}

impl<T: Copy> Ring<T> {
    fn new(n: usize, nul: T) -> Self {
        Self {
            buf: vec![nul; 2 * n],
            pos: 0,
            n,
        }
    }

    fn duw(&mut self, x: T) {
        self.pos = (self.pos + 1) % self.n;
        self.buf[self.pos] = x;
        self.buf[self.pos + self.n] = x;
    }

    /// Oudste..nieuwste.
    fn venster(&self) -> &[T] {
        &self.buf[self.pos + 1..=self.pos + self.n]
    }
}

/// Decimerend FIR-filter voor complexe samples: filtert en houdt elke `factor`-de sample.
#[derive(Debug, Clone)]
pub struct Decimator {
    h: Vec<f32>, // omgekeerd: h[n-1] hoort bij de nieuwste sample
    ring: Ring<C32>,
    factor: usize,
    teller: usize,
}

impl Decimator {
    pub fn new(h: Vec<f32>, factor: usize) -> Self {
        assert!(factor >= 1);
        let n = h.len();
        Self {
            h: h.into_iter().rev().collect(),
            ring: Ring::new(n, C32::NUL),
            factor,
            teller: 0,
        }
    }

    pub fn factor(&self) -> usize {
        self.factor
    }

    pub fn verwerk(&mut self, invoer: &[C32], uit: &mut Vec<C32>) {
        for &x in invoer {
            self.ring.duw(x);
            self.teller += 1;
            if self.teller == self.factor {
                self.teller = 0;
                let (mut re, mut im) = (0.0f32, 0.0f32);
                for (v, &c) in self.ring.venster().iter().zip(&self.h) {
                    re += v.re * c;
                    im += v.im * c;
                }
                uit.push(C32::new(re, im));
            }
        }
    }
}

/// FIR-filter voor reële samples (zonder decimatie).
#[derive(Debug, Clone)]
pub struct FirReeel {
    h: Vec<f32>,
    ring: Ring<f32>,
}

impl FirReeel {
    pub fn new(h: Vec<f32>) -> Self {
        let n = h.len();
        Self {
            h: h.into_iter().rev().collect(),
            ring: Ring::new(n, 0.0),
        }
    }

    pub fn stap(&mut self, x: f32) -> f32 {
        self.ring.duw(x);
        self.ring
            .venster()
            .iter()
            .zip(&self.h)
            .map(|(v, c)| v * c)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Versterking (lineair) van een complexe toon `f` (Hz) door een decimator op `fs`.
    fn versterking(d: &mut Decimator, fs: f32, f: f32) -> f32 {
        let n = 40_000;
        let inv: Vec<C32> = (0..n)
            .map(|k| {
                let p = 2.0 * PI * f * k as f32 / fs;
                C32::new(p.cos(), p.sin())
            })
            .collect();
        let mut uit = Vec::new();
        d.verwerk(&inv, &mut uit);
        let staart = &uit[uit.len() / 2..];
        (staart.iter().map(|z| z.norm_sqr()).sum::<f32>() / staart.len() as f32).sqrt()
    }

    #[test]
    fn laagdoorlaat_heeft_dc_versterking_een_en_is_symmetrisch() {
        let h = laagdoorlaat(63, 0.1);
        assert!((h.iter().sum::<f32>() - 1.0).abs() < 1e-5);
        for i in 0..h.len() {
            assert!((h[i] - h[h.len() - 1 - i]).abs() < 1e-7);
        }
    }

    #[test]
    fn decimator_laat_doorlaatband_door_en_dempt_aliassen() {
        let fs = 128_000.0;
        let taps = taps_voor(fs, 5_600.0);
        let mut d = Decimator::new(laagdoorlaat(taps, 12_800.0 / fs), 5);
        assert!((versterking(&mut d, fs, 3_000.0) - 1.0).abs() < 0.01);
        let mut d = Decimator::new(laagdoorlaat(taps, 12_800.0 / fs), 5);
        // 30 kHz zou zonder filter op 4,4 kHz terechtkomen
        let alias = versterking(&mut d, fs, 30_000.0);
        assert!(20.0 * alias.log10() < -60.0, "alias {alias}");
    }

    #[test]
    fn fir_reeel_laat_dc_door() {
        let mut f = FirReeel::new(laagdoorlaat(31, 0.2));
        let mut y = 0.0;
        for _ in 0..100 {
            y = f.stap(0.5);
        }
        assert!((y - 0.5).abs() < 1e-5);
    }
}
