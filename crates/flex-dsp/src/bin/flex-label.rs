//! flex-label: labelt FLEX 1600/2 frames uit IQ-opnames (cs16 of cu8) en schrijft per geldig frame
//! een `.npz`-bestand met `iq` (`complex64`), `bits` (`uint8`) en `masker` (`uint8`).
//!
//! Dit is ML-1 uit `docs/flex-decoder/BOUWPLAN.md` en `ML-DEMODULATOR.md §3`:
//! - alleen frames met een geldig FIW en minstens `--min-goed` BCH-gecontroleerde codewoorden worden bewaard;
//! - alleen codewoorden met `fouten <= --max-fouten` en kloppende even pariteit krijgen `masker = 1`;
//! - geen meldingstekst in de logs of bestandsnamen (privacyregel).
//!
//! Gebruik:
//! ```text
//! flex-label --uit /pad/dataset < opname.cs16
//! flex-label --invoer cu8 --fs 1024000 --verschuiving 25000 --uit /pad/dataset < opname.cu8
//! ```

use flex::bch;
use flex::frame::{DATA_BITS, DATA_START, FIW_START, NA_SYNC1, WOORDEN, deinterleave, lees_fiw, snelheid, woord};
use flex::Snelheid;
use flex_dsp::framesync::{FrameZoeker, RuweFrame};
use flex_dsp::npz::{npy_complex64, npy_u8, schrijf_npz};
use flex_dsp::{C32, Instelling, Ontvanger};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read};
use std::path::PathBuf;

const SPS: usize = 16;
/// Ringbuffer van basisband-IQ-samples rond elk frame (macht van 2, > ~5,1 s op 25,6 kS/s).
const IQ_HIST: usize = 1 << 17;

const HULP: &str = "\
flex-label: basisband-IQ (cs16) of ruwe IQ (cu8) -> gelabelde .npz-frames voor scripts/ml/demod/train.py

Gebruik: flex-label --uit MAP [opties] < invoer

  --uit MAP            uitvoermap voor .npz-bestanden (verplicht; wordt aangemaakt)
  --invoer SOORT       cs16 (basisband-IQ int16 LE, 25600 S/s, standaard) of cu8 (ruwe RTL-SDR-IQ)
  --fs HZ              samplerate bij cu8 (standaard 1024000)
  --verschuiving HZ    plaats van het signaal t.o.v. de afstemfrequentie bij cu8 (standaard 0)
  --max-fouten N       max. aantal gecorrigeerde BCH-bits om een woord te labelen (standaard 0 = streng)
  --min-goed N         min. aantal gelabelde codewoorden per frame om op te slaan (standaard 80 van 88)
  --max-frames N       stop na N opgeslagen frames (0 = onbeperkt)
  --prefix TEKST       voorvoegsel voor bestandsnamen (standaard: frame)
  -h, --help           deze hulp

Let op: datasets bevatten echte P2000-uitzendingen; nooit in git of op een blijvende externe plek zetten.
";

struct Opties {
    uit: PathBuf,
    invoer: String,
    fs: u32,
    verschuiving: f64,
    max_fouten: u32,
    min_goed: usize,
    max_frames: usize,
    prefix: String,
}

fn lees_opties() -> Result<Opties, String> {
    let mut uit = None;
    let mut invoer = "cs16".to_string();
    let mut fs = 1_024_000u32;
    let mut verschuiving = 0.0f64;
    let mut max_fouten = 0u32;
    let mut min_goed = 80usize;
    let mut max_frames = 0usize;
    let mut prefix = "frame".to_string();

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut w = || args.next().ok_or_else(|| format!("{a} mist een waarde"));
        match a.as_str() {
            "--uit" => uit = Some(PathBuf::from(w()?)),
            "--invoer" => invoer = w()?,
            "--fs" => fs = w()?.parse().map_err(|e| format!("--fs: {e}"))?,
            "--verschuiving" => verschuiving = w()?.parse().map_err(|e| format!("--verschuiving: {e}"))?,
            "--max-fouten" => max_fouten = w()?.parse().map_err(|e| format!("--max-fouten: {e}"))?,
            "--min-goed" => min_goed = w()?.parse().map_err(|e| format!("--min-goed: {e}"))?,
            "--max-frames" => max_frames = w()?.parse().map_err(|e| format!("--max-frames: {e}"))?,
            "--prefix" => prefix = w()?,
            "-h" | "--help" => {
                print!("{HULP}");
                std::process::exit(0);
            }
            other => return Err(format!("onbekende optie {other:?}")),
        }
    }
    let uit = uit.ok_or_else(|| "geef --uit MAP op (zie --help)".to_string())?;
    if !matches!(invoer.as_str(), "cs16" | "cu8") {
        return Err(format!("onbekende invoer {invoer:?} (kies cs16 of cu8)"));
    }
    if min_goed > WOORDEN {
        return Err(format!("--min-goed ({min_goed}) kan niet groter zijn dan {WOORDEN}"));
    }
    Ok(Opties {
        uit,
        invoer,
        fs,
        verschuiving,
        max_fouten,
        min_goed,
        max_frames,
        prefix,
    })
}

struct GelabeldFrame {
    cyclus: u8,
    frame: u8,
    iq: Vec<(f32, f32)>,
    bits: Vec<u8>,
    masker: Vec<u8>,
    goed: usize,
}

/// Zet één `RuweFrame` om in een `GelabeldFrame` als het frame voldoet aan de kwaliteitseisen.
fn label_frame(f: &RuweFrame, iq_hist: &[C32], iq_totaal: u64, max_fouten: u32, min_goed: usize) -> Option<GelabeldFrame> {
    if snelheid(f.code) != Some(Snelheid::B1600F2) || f.zacht.len() < NA_SYNC1 {
        return None;
    }
    let fiw_ruw = woord(f.zacht[FIW_START..FIW_START + 32].iter().map(|&s| s > 0.0));
    let fiw = lees_fiw(fiw_ruw)?;
    if fiw.fouten > max_fouten || !bch::pariteit_klopt(fiw_ruw) {
        return None;
    }

    // Exacte IQ-grenzen voor de DATA_BITS datasymbolen na sync 1
    let start = f.sample.checked_add((DATA_START * SPS + 1) as u64)?;
    let n_samp = DATA_BITS * SPS;
    let eind = start.checked_add(n_samp as u64)?;
    if eind > iq_totaal || iq_totaal - start > IQ_HIST as u64 {
        return None;
    }

    let hard_bits: Vec<bool> = f.zacht[DATA_START..NA_SYNC1].iter().map(|&s| s > 0.0).collect();
    let ruwe = deinterleave(&hard_bits);
    let mut schone = [None; WOORDEN];
    let mut goed = 0usize;
    for (slot, &ruw) in schone.iter_mut().zip(ruwe.iter()) {
        if !bch::pariteit_klopt(ruw) && max_fouten == 0 {
            continue;
        }
        if let Some((data, n_fout)) = bch::corrigeer_lucht(ruw)
            && n_fout <= max_fouten
        {
            *slot = Some(bch::codeer_lucht(data));
            goed += 1;
        }
    }
    if goed < min_goed {
        return None;
    }

    // Schrijf de goedgekeurde 32-bits codewoorden terug naar de 2816 symboolposities (omgekeerde de-interleaving)
    let mut bits = vec![0u8; DATA_BITS];
    let mut masker = vec![0u8; DATA_BITS];
    for c in 0..DATA_BITS {
        let idx = ((c >> 5) & !7) | (c & 7);
        let bit_pos = (c >> 3) & 31;
        if let Some(w) = schone[idx] {
            bits[c] = ((w >> bit_pos) & 1) as u8;
            masker[c] = 1;
        }
    }

    let mut iq = Vec::with_capacity(n_samp);
    for s in start..eind {
        let c = iq_hist[(s as usize) & (IQ_HIST - 1)];
        // Als de sync omgekeerd gevonden werd, conjugeren we zodat de frequentierichting overeenkomt met `bits`
        let im = if f.omgekeerd { -c.im } else { c.im };
        iq.push((c.re, im));
    }

    Some(GelabeldFrame {
        cyclus: fiw.cyclus,
        frame: fiw.frame,
        iq,
        bits,
        masker,
        goed,
    })
}

fn main() {
    let o = match lees_opties() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("flex-label: {e}");
            std::process::exit(2);
        }
    };
    if let Err(e) = fs::create_dir_all(&o.uit) {
        eprintln!("flex-label: kan {} niet aanmaken: {e}", o.uit.display());
        std::process::exit(1);
    }

    let mut stdin = io::stdin().lock();
    let mut buf = vec![0u8; 64 * 1024];
    let mut ontvanger = (o.invoer == "cu8").then(|| {
        Ontvanger::new(Instelling {
            fs_in: o.fs,
            verschuiving_hz: o.verschuiving,
        })
        .unwrap_or_else(|e| {
            eprintln!("flex-label: {e}");
            std::process::exit(2);
        })
    });
    let mut zoeker = FrameZoeker::new();
    let mut iq_hist = vec![C32::NUL; IQ_HIST];
    let mut iq_totaal = 0u64;
    let mut iq_blok = Vec::new();
    let mut frames_uit = Vec::new();

    let mut gezien = 0usize;
    let mut opgeslagen = 0usize;
    let mut totaal_mask = 0u64;

    loop {
        let n = match stdin.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                eprintln!("flex-label: leesfout: {e}");
                std::process::exit(1);
            }
        };
        iq_blok.clear();
        if let Some(ont) = ontvanger.as_mut() {
            iq_blok.extend_from_slice(ont.verwerk_cu8(&buf[..n]).iq);
        } else {
            // cs16le: 4 bytes per complex sample
            for ch in buf[..n & !3].as_chunks::<4>().0 {
                let re = i16::from_le_bytes([ch[0], ch[1]]) as f32 / 32768.0;
                let im = i16::from_le_bytes([ch[2], ch[3]]) as f32 / 32768.0;
                iq_blok.push(C32::new(re, im));
            }
        }
        for &c in &iq_blok {
            iq_hist[(iq_totaal as usize) & (IQ_HIST - 1)] = c;
            iq_totaal += 1;
        }
        frames_uit.clear();
        zoeker.verwerk(&iq_blok, &mut frames_uit);

        for f in &frames_uit {
            gezien += 1;
            if let Some(gf) = label_frame(f, &iq_hist, iq_totaal, o.max_fouten, o.min_goed) {
                let pad = o.uit.join(format!(
                    "{}_{opgeslagen:05}_c{:02}_f{:03}.npz",
                    o.prefix, gf.cyclus, gf.frame
                ));
                let file = match File::create(&pad) {
                    Ok(f) => f,
                    Err(e) => {
                        eprintln!("flex-label: kan {} niet schrijven: {e}", pad.display());
                        std::process::exit(1);
                    }
                };
                let mut w = BufWriter::new(file);
                let entries = [
                    ("iq.npy", npy_complex64(&gf.iq)),
                    ("bits.npy", npy_u8(&gf.bits)),
                    ("masker.npy", npy_u8(&gf.masker)),
                ];
                if let Err(e) = schrijf_npz(&mut w, &entries) {
                    eprintln!("flex-label: schrijffout bij {}: {e}", pad.display());
                    std::process::exit(1);
                }
                opgeslagen += 1;
                totaal_mask += (gf.goed * 32) as u64;
                if o.max_frames > 0 && opgeslagen >= o.max_frames {
                    eprintln!(
                        "flex-label: klaar (max bereikt): gezien={gezien} opgeslagen={opgeslagen} gem_bits={:.0}",
                        totaal_mask as f64 / opgeslagen.max(1) as f64
                    );
                    return;
                }
            }
        }
    }

    eprintln!(
        "flex-label: klaar: gezien={gezien} opgeslagen={opgeslagen} gem_bits={:.0}",
        totaal_mask as f64 / opgeslagen.max(1) as f64
    );
}
