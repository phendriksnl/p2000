//! Doorlopende ontvangst van ruwe RTL-SDR-blokken, zonder netwerk of bestanden.
pub mod uitvoer;

use flex::frame::Framelaag;
use flex_dsp::{Instelling, Ontvanger, framesync::{FrameZoeker, RuweFrame}};
use std::time::SystemTime;

/// Alleen exacte A-woorden tellen als kandidaat; een beschadigd woord is geen bewijs voor een modus.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Modi {
    pub f2_1600: u64,
    pub f2_3200: u64,
    pub f4_1600: u64,
    pub f4_3200: u64,
    pub afwijkend: u64,
}

impl Modi {
    fn tel(&mut self, code: u16) {
        let teller = match code {
            0x870C => &mut self.f2_1600,
            0x7B18 => &mut self.f2_3200,
            0xB068 => &mut self.f4_1600,
            0xDEA0 | 0x4C7C => &mut self.f4_3200,
            _ => &mut self.afwijkend,
        };
        *teller += 1;
    }
}

pub struct Decoder {
    radio: Ontvanger,
    zoeker: FrameZoeker,
    laag: Framelaag,
    frames: Vec<RuweFrame>,
}

impl Decoder {
    pub fn nieuw(fs_in: u32, verschuiving_hz: f64) -> Result<Self, String> {
        Ok(Self {
            radio: Ontvanger::new(Instelling { fs_in, verschuiving_hz }).map_err(|e| e.to_string())?,
            zoeker: FrameZoeker::new(), laag: Framelaag::new(), frames: Vec::new(),
        })
    }

    pub fn cu8(&mut self, data: &[u8], node: &str, modi: &mut Modi, mut uit: impl FnMut(serde_json::Value)) {
        self.frames.clear();
        self.zoeker.verwerk(self.radio.verwerk_cu8(data).iq, &mut self.frames);
        for f in &self.frames {
            modi.tel(f.code);
            for b in self.laag.verwerk(f.code, &f.zacht).berichten {
                uit(uitvoer::payload(&b, node, SystemTime::now(), "flex-decoder"));
            }
        }
    }
}

#[test]
fn beschadigd_is_geen_nieuwe_modus() {
    let mut m = Modi::default();
    for code in [0x870C,0x870D,0x7B18,0xB068,0xDEA0,0x4C7C] { m.tel(code); }
    assert_eq!(m, Modi { f2_1600:1, f2_3200:1, f4_1600:1, f4_3200:2, afwijkend:1 });
}
