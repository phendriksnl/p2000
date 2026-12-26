//! Frequentie verschuiven: vermenigvuldigen met e^(-j·2π·f·n/fs). Wordt gebruikt omdat we naast de
//! P2000-frequentie afstemmen (de DC-piek van de RTL-SDR valt dan buiten het signaal).

use crate::C32;
use std::f64::consts::TAU;

#[derive(Debug, Clone)]
pub struct Mixer {
    stap: f64,
    fase: f64,
}

impl Mixer {
    /// Schuift een signaal op `+verschuiving_hz` naar 0 Hz.
    pub fn new(verschuiving_hz: f64, fs: f64) -> Self {
        Self {
            stap: -TAU * verschuiving_hz / fs,
            fase: 0.0,
        }
    }

    pub fn verwerk(&mut self, x: &mut [C32]) {
        if self.stap == 0.0 {
            return;
        }
        for v in x {
            let (s, c) = (self.fase as f32).sin_cos();
            *v = *v * C32::new(c, s);
            self.fase += self.stap;
            if self.fase.abs() > TAU {
                self.fase %= TAU;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schuift_toon_naar_dc() {
        let fs = 1_024_000.0;
        let f = 25_000.0;
        let mut x: Vec<C32> = (0..10_000)
            .map(|k| {
                let p = (TAU * f * k as f64 / fs) as f32;
                C32::new(p.cos(), p.sin())
            })
            .collect();
        Mixer::new(f, fs).verwerk(&mut x);
        for z in &x[9_000..] {
            assert!((z.re - 1.0).abs() < 1e-3 && z.im.abs() < 1e-3, "{z:?}");
        }
    }
}
