//! Lineaire herbemonstering van een reëel, al laagdoorlaat-gefilterd signaal (FM-audio 25,6 kHz → 22 050 Hz).
//! Lineair is hier genoeg: na het audiofilter zit er niets boven ±5 kHz.

#[derive(Debug, Clone)]
pub struct Lineair {
    stap: f64,
    pos: f64,
    vorig: f32,
}

impl Lineair {
    pub fn new(fs_in: f64, fs_uit: f64) -> Self {
        Self {
            stap: fs_in / fs_uit,
            pos: 0.0,
            vorig: 0.0,
        }
    }

    /// Eén invoersample; schrijft 0, 1 of meer uitvoersamples.
    pub fn stap(&mut self, x: f32, uit: &mut Vec<f32>) {
        while self.pos < 1.0 {
            uit.push(self.vorig + (x - self.vorig) * self.pos as f32);
            self.pos += self.stap;
        }
        self.pos -= 1.0;
        self.vorig = x;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verhouding_klopt() {
        let mut r = Lineair::new(25_600.0, 22_050.0);
        let mut uit = Vec::new();
        for _ in 0..25_600 {
            r.stap(1.0, &mut uit);
        }
        assert!((uit.len() as i64 - 22_050).abs() <= 1, "{}", uit.len());
        assert!(uit[10..].iter().all(|&v| (v - 1.0).abs() < 1e-6));
    }
}
