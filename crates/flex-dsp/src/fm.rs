//! FM-discriminator: Δθ = arg(s[k] · conj(s[k-1])), in radialen per sample. De vorige sample blijft
//! bewaard tussen buffers, zodat er op de grens niets verspringt.

use crate::C32;

#[derive(Debug, Clone, Default)]
pub struct Discriminator {
    vorig: C32,
}

impl Discriminator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn verwerk(&mut self, x: &[C32], uit: &mut Vec<f32>) {
        for &s in x {
            uit.push((s * self.vorig.conj()).arg());
            self.vorig = s;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    #[test]
    fn geeft_frequentie_van_een_toon() {
        let fs = 25_600.0;
        let f = 4_800.0;
        let x: Vec<C32> = (0..100)
            .map(|k| {
                let p = TAU * f * k as f32 / fs;
                C32::new(p.cos(), p.sin())
            })
            .collect();
        let mut d = Discriminator::new();
        let mut uit = Vec::new();
        d.verwerk(&x[..50], &mut uit);
        d.verwerk(&x[50..], &mut uit); // over de buffergrens heen
        for &w in &uit[1..] {
            assert!((w * fs / TAU - f).abs() < 1.0);
        }
    }
}
