//! DSP voor de FLEX-ontvanger (BOUWPLAN fase 2, eerste stuk): van ruwe RTL-SDR-IQ (u8-paren) naar
//!
//! - **basisband-IQ** op [`IQ_FS`] = 25,6 kS/s (16 samples per symbool bij 1600 baud): de invoer voor de
//!   eigen framelaag en de ML-demodulator (zie `docs/flex-decoder/ML-DEMODULATOR.md`);
//! - **FM-audio** op [`AUDIO_FS`] = 22 050 Hz, s16, geschaald als `rtl_fm -M fm`: de invoer voor
//!   `multimon-ng -a FLEX -t raw`, de referentiedecoder.
//!
//! [`framesync`] haalt daar per FLEX-frame de zachte symbolen uit (symboolklok uit de sync).
//!
//! Zonder externe afhankelijkheden (alleen `flex`, ook zonder afhankelijkheden). Alleen ontvangen: niets in deze crate maakt een zender aan; de tests
//! synthetiseren FSK alleen in het geheugen.

pub mod fir;
pub mod fm;
pub mod framesync;
pub mod keten;
pub mod mixer;
pub mod npz;
pub mod resample;

pub use keten::{AUDIO_FS, IQ_FS, Instelling, Ontvanger};

/// Complex getal (f32). Eigen type om `num-complex` te vermijden.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct C32 {
    pub re: f32,
    pub im: f32,
}

impl C32 {
    pub const NUL: C32 = C32 { re: 0.0, im: 0.0 };

    pub const fn new(re: f32, im: f32) -> Self {
        Self { re, im }
    }

    pub fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }

    pub fn norm_sqr(self) -> f32 {
        self.re * self.re + self.im * self.im
    }

    /// Hoek in radialen (-π..π].
    pub fn arg(self) -> f32 {
        self.im.atan2(self.re)
    }
}

impl std::ops::Add for C32 {
    type Output = C32;
    fn add(self, o: C32) -> C32 {
        C32::new(self.re + o.re, self.im + o.im)
    }
}

impl std::ops::Mul for C32 {
    type Output = C32;
    fn mul(self, o: C32) -> C32 {
        C32::new(
            self.re * o.re - self.im * o.im,
            self.re * o.im + self.im * o.re,
        )
    }
}

impl std::ops::Mul<f32> for C32 {
    type Output = C32;
    fn mul(self, s: f32) -> C32 {
        C32::new(self.re * s, self.im * s)
    }
}
