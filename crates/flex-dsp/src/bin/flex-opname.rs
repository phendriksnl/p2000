//! flex-opname: ruwe RTL-SDR-IQ (cu8 op stdin, van `rtl_sdr -`) → tegelijk
//!
//! 1. **basisband-IQ** (cs16le, 25,6 kS/s) in bestanden per periode (standaard een uur, UTC) met een
//!    JSON-bestand ernaast: het ruwe materiaal voor de eigen DSP en de ML-demodulator;
//! 2. **FM-audio** (s16le, 22 050 Hz) naar stdout of een bestand: de invoer voor `multimon-ng -a FLEX -t raw -`,
//!    zodat de referentiedecoder op precies hetzelfde signaal draait.
//!
//! ```text
//! rtl_sdr -f 169625000 -s 1024000 -g 40 - \
//!   | flex-opname --fs 1024000 --verschuiving 25000 --map /srv/opnames/iq --max-gb 50 --audio - \
//!   | multimon-ng -q -a FLEX -t raw - | flex-decoder --node sdr-test
//! ```
//!
//! Alleen ontvangen. De opnames bevatten echte P2000-meldingen: buiten git en niet delen.

use flex_dsp::{IQ_FS, Instelling, Ontvanger};
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const HULP: &str = "\
flex-opname: RTL-SDR cu8 (stdin) -> basisband-IQ-bestanden + FM-audio voor multimon-ng

Gebruik: flex-opname [opties] < invoer.cu8

  --fs HZ              samplerate van de invoer, veelvoud van 25600 (standaard 1024000)
  --verschuiving HZ    plaats van het P2000-signaal t.o.v. de afstemfrequentie (standaard 0;
                       bij afstemmen op 169,625 MHz: 25000)
  --map MAP            schrijf basisband-IQ (cs16le, 25600 S/s) in bestanden per periode naar MAP
  --periode SECONDEN   lengte van één IQ-bestand (standaard 3600, op de klok uitgelijnd)
  --max-gb GB          ruim de oudste IQ-bestanden op boven deze grootte (standaard 50)
  --audio PAD|-        FM-audio (s16le, 22050 Hz) naar een bestand of stdout (-)
  --meta SLEUTEL=WAARDE  extra gegevens in de JSON naast elk IQ-bestand (herhaalbaar),
                       bijv. --meta freq_hz=169650000 --meta gain=40 --meta node=sdr-test
  -h, --help           deze hulp

Elke minuut gaat een regel met niveau en oversturing naar stderr (journal).
";

struct Opties {
    fs: u32,
    verschuiving: f64,
    map: Option<PathBuf>,
    periode: u64,
    max_bytes: u64,
    audio: Option<String>,
    meta: Vec<(String, String)>,
}

fn lees_opties() -> Result<Opties, String> {
    let mut o = Opties {
        fs: 1_024_000,
        verschuiving: 0.0,
        map: None,
        periode: 3600,
        max_bytes: 50 << 30,
        audio: None,
        meta: Vec::new(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut waarde = || args.next().ok_or_else(|| format!("{a} mist een waarde"));
        match a.as_str() {
            "--fs" => o.fs = waarde()?.parse().map_err(|e| format!("--fs: {e}"))?,
            "--verschuiving" => {
                o.verschuiving = waarde()?
                    .parse()
                    .map_err(|e| format!("--verschuiving: {e}"))?
            }
            "--map" => o.map = Some(PathBuf::from(waarde()?)),
            "--periode" => {
                o.periode = waarde()?.parse().map_err(|e| format!("--periode: {e}"))?;
                if o.periode < 10 {
                    return Err("--periode moet minstens 10 s zijn".into());
                }
            }
            "--max-gb" => {
                let gb: f64 = waarde()?.parse().map_err(|e| format!("--max-gb: {e}"))?;
                o.max_bytes = (gb * (1u64 << 30) as f64) as u64;
            }
            "--audio" => o.audio = Some(waarde()?),
            "--meta" => {
                let kv = waarde()?;
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| format!("--meta verwacht SLEUTEL=WAARDE, niet {kv:?}"))?;
                o.meta.push((k.to_owned(), v.to_owned()));
            }
            "-h" | "--help" => {
                print!("{HULP}");
                std::process::exit(0);
            }
            other => return Err(format!("onbekende optie {other:?}")),
        }
    }
    if o.map.is_none() && o.audio.is_none() {
        return Err("geef --map en/of --audio".into());
    }
    Ok(o)
}

fn nu() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Unix-seconden → (jaar, maand, dag, uur, minuut, seconde) in UTC (Hinnant, civil_from_days).
fn utc(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let dagen = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    let z = dagen + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (
        y,
        m,
        d,
        (rest / 3600) as u32,
        (rest % 3600 / 60) as u32,
        (rest % 60) as u32,
    )
}

fn iso(secs: f64) -> String {
    let (y, m, d, h, mi, s) = utc(secs.floor() as i64);
    let ms = ((secs - secs.floor()) * 1000.0) as u32;
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{ms:03}Z")
}

fn bestandsnaam(secs: f64) -> String {
    let (y, m, d, h, mi, s) = utc(secs.floor() as i64);
    format!("iq-{y:04}{m:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

fn json_tekst(s: &str) -> String {
    let mut uit = String::with_capacity(s.len() + 2);
    uit.push('"');
    for c in s.chars() {
        match c {
            '"' => uit.push_str("\\\""),
            '\\' => uit.push_str("\\\\"),
            c if (c as u32) < 0x20 => uit.push_str(&format!("\\u{:04x}", c as u32)),
            c => uit.push(c),
        }
    }
    uit.push('"');
    uit
}

/// Eén IQ-bestand in wording.
struct Bestand {
    basis: PathBuf,
    w: BufWriter<File>,
    periode: u64,
    start_klok: f64,
    start_stroom: f64,
    samples: u64,
    vermogen_som: f64,
    clips: u64,
    samples_in: u64,
}

struct Opname {
    map: PathBuf,
    periode: u64,
    max_bytes: u64,
    fs_in: u32,
    verschuiving: f64,
    meta: Vec<(String, String)>,
    huidig: Option<Bestand>,
}

impl Opname {
    fn sidecar(&self, b: &Bestand, open: bool) -> io::Result<()> {
        let mut j = String::from("{\n");
        j += "  \"versie\": 1,\n";
        j += "  \"formaat\": \"cs16le\",\n";
        j += &format!("  \"fs\": {IQ_FS},\n");
        j += "  \"schaal\": 16384,\n";
        j += &format!("  \"fs_sdr\": {},\n", self.fs_in);
        j += &format!("  \"verschuiving_hz\": {},\n", self.verschuiving);
        j += &format!("  \"start_utc\": {},\n", json_tekst(&iso(b.start_stroom)));
        j += &format!("  \"start_unix\": {:.3},\n", b.start_stroom);
        j += &format!("  \"start_klok_unix\": {:.3},\n", b.start_klok);
        j += &format!("  \"samples\": {},\n", b.samples);
        if !open {
            let duur = nu() - b.start_klok;
            let verwacht = duur * IQ_FS as f64;
            j += &format!("  \"duur_klok_s\": {duur:.3},\n");
            j += &format!(
                "  \"verloren_schatting_s\": {:.3},\n",
                ((verwacht - b.samples as f64) / IQ_FS as f64).max(0.0)
            );
            let p = if b.samples > 0 {
                10.0 * (b.vermogen_som / b.samples as f64).max(1e-20).log10()
            } else {
                -200.0
            };
            j += &format!("  \"vermogen_dbfs\": {p:.2},\n");
            let cf = if b.samples_in > 0 {
                b.clips as f64 / (2 * b.samples_in) as f64
            } else {
                0.0
            };
            j += &format!("  \"clip_fractie\": {cf:.6},\n");
        }
        j += "  \"meta\": {";
        for (i, (k, v)) in self.meta.iter().enumerate() {
            j += &format!(
                "{}{}: {}",
                if i == 0 { "" } else { ", " },
                json_tekst(k),
                json_tekst(v)
            );
        }
        j += "},\n";
        j += &format!("  \"open\": {open}\n}}\n");
        let pad = b.basis.with_extension("json");
        let tmp = b.basis.with_extension("json.tmp");
        fs::write(&tmp, j)?;
        fs::rename(tmp, pad)
    }

    fn sluit(&mut self) -> io::Result<()> {
        if let Some(mut b) = self.huidig.take() {
            b.w.flush()?;
            self.sidecar(&b, false)?;
        }
        Ok(())
    }

    /// Tussenstand in de JSON (samples tot nu toe), zodat een afgebroken opname bruikbare gegevens houdt.
    fn tussenstand(&mut self) -> io::Result<()> {
        if let Some(mut b) = self.huidig.take() {
            let r = b.w.flush().and_then(|_| self.sidecar(&b, true));
            self.huidig = Some(b);
            r?;
        }
        Ok(())
    }

    fn open(&mut self, periode: u64, start_stroom: f64) -> io::Result<()> {
        let klok = nu();
        let basis = self.map.join(bestandsnaam(klok));
        let f = File::create(basis.with_extension("cs16"))?;
        let b = Bestand {
            basis,
            w: BufWriter::with_capacity(1 << 20, f),
            periode,
            start_klok: klok,
            start_stroom,
            samples: 0,
            vermogen_som: 0.0,
            clips: 0,
            samples_in: 0,
        };
        self.sidecar(&b, true)?;
        self.huidig = Some(b);
        self.ruim_op()
    }

    /// Oudste IQ-bestanden (en hun JSON) weg zolang de map boven `max_bytes` zit.
    fn ruim_op(&self) -> io::Result<()> {
        let mut lijst: Vec<(String, u64)> = fs::read_dir(&self.map)?
            .filter_map(Result::ok)
            .filter_map(|e| {
                let naam = e.file_name().into_string().ok()?;
                let grootte = e.metadata().ok()?.len();
                naam.ends_with(".cs16").then_some((naam, grootte))
            })
            .collect();
        lijst.sort();
        let huidig = self.huidig.as_ref().map(|b| b.basis.with_extension("cs16"));
        let mut totaal: u64 = lijst.iter().map(|(_, g)| g).sum();
        for (naam, grootte) in lijst {
            if totaal <= self.max_bytes {
                break;
            }
            let pad = self.map.join(&naam);
            if Some(&pad) == huidig.as_ref() {
                continue;
            }
            fs::remove_file(&pad)?;
            let _ = fs::remove_file(pad.with_extension("json"));
            eprintln!("opgeruimd: {naam} ({} MB)", grootte >> 20);
            totaal -= grootte;
        }
        Ok(())
    }

    fn schrijf(
        &mut self,
        iq: &[flex_dsp::C32],
        stroom_tijd: f64,
        stat: (u64, u64),
    ) -> io::Result<()> {
        let periode = nu() as u64 / self.periode;
        if self.huidig.as_ref().map(|b| b.periode) != Some(periode) {
            self.sluit()?;
            self.open(periode, stroom_tijd)?;
        }
        let b = self.huidig.as_mut().expect("net geopend");
        let mut buf = Vec::with_capacity(iq.len() * 4);
        for z in iq {
            b.vermogen_som += z.norm_sqr() as f64;
            let i = (z.re * 16_384.0).round().clamp(-32_768.0, 32_767.0) as i16;
            let q = (z.im * 16_384.0).round().clamp(-32_768.0, 32_767.0) as i16;
            buf.extend_from_slice(&i.to_le_bytes());
            buf.extend_from_slice(&q.to_le_bytes());
        }
        b.samples += iq.len() as u64;
        b.samples_in += stat.0;
        b.clips += stat.1;
        b.w.write_all(&buf)
    }
}

fn main() {
    let o = match lees_opties() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}\n\n{HULP}");
            std::process::exit(2);
        }
    };
    if let Err(e) = draai(o) {
        eprintln!("flex-opname: {e}");
        std::process::exit(1);
    }
}

fn draai(o: Opties) -> io::Result<()> {
    let mut ontvanger = Ontvanger::new(Instelling {
        fs_in: o.fs,
        verschuiving_hz: o.verschuiving,
    })
    .map_err(io::Error::other)?;

    let mut opname = match &o.map {
        Some(map) => {
            fs::create_dir_all(map)?;
            Some(Opname {
                map: map.clone(),
                periode: o.periode,
                max_bytes: o.max_bytes,
                fs_in: o.fs,
                verschuiving: o.verschuiving,
                meta: o.meta.clone(),
                huidig: None,
            })
        }
        None => None,
    };
    // stdout niet via `io::stdout()`: dat is een LineWriter, die bij elke 0x0A-byte doorspoelt. Dan komen er
    // writes met een oneven lengte in de pipe, en multimon-ng leest daarna hoge en lage bytes verwisseld
    // ("noninteger number of samples read"). Eén write per blok (< PIPE_BUF) houdt de samples heel.
    let mut audio: Option<Box<dyn Write>> = match o.audio.as_deref() {
        Some("-") => {
            use std::os::fd::AsFd;
            Some(Box::new(File::from(
                io::stdout().as_fd().try_clone_to_owned()?,
            )))
        }
        Some(pad) => Some(Box::new(BufWriter::new(File::create(Path::new(pad))?))),
        None => None,
    };

    let mut stdin = io::stdin().lock();
    // ±16 ms bij 1,024 MS/s; even, zodat paren heel blijven (een losse byte vangt Ontvanger op).
    let mut buf = vec![0u8; 32_768];
    let mut t0: Option<f64> = None;
    let mut iq_totaal: u64 = 0;
    let mut volgende_log = nu() + 60.0;
    let mut log_stat = (0u64, 0u64, 0.0f64, 0u64); // in, clips, vermogen, iq
    let mut abuf = Vec::new();
    loop {
        let n = match stdin.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let t0 = *t0.get_or_insert_with(nu);
        let blok = ontvanger.verwerk_cu8(&buf[..n]);
        let iq_len = blok.iq.len() as u64;
        if let Some(w) = audio.as_mut() {
            abuf.clear();
            for s in blok.audio {
                abuf.extend_from_slice(&s.to_le_bytes());
            }
            w.write_all(&abuf)?;
            w.flush()?;
        }
        let iq = blok.iq.to_vec();
        let stat = ontvanger.neem_statistiek();
        if let Some(op) = opname.as_mut() {
            let stroom_tijd = t0 + iq_totaal as f64 / IQ_FS as f64;
            op.schrijf(&iq, stroom_tijd, (stat.samples_in, stat.clips))?;
        }
        iq_totaal += iq_len;
        log_stat.0 += stat.samples_in;
        log_stat.1 += stat.clips;
        log_stat.2 += stat.vermogen_som;
        log_stat.3 += stat.samples_iq;

        let klok = nu();
        if klok >= volgende_log {
            let achter = (klok - t0) - iq_totaal as f64 / IQ_FS as f64;
            let p = 10.0 * (log_stat.2 / log_stat.3.max(1) as f64).max(1e-20).log10();
            let cf = log_stat.1 as f64 / (2 * log_stat.0.max(1)) as f64;
            eprintln!(
                "niveau {p:.1} dBFS, oversturing {:.3} %, achterstand t.o.v. klok {achter:.2} s",
                cf * 100.0
            );
            log_stat = (0, 0, 0.0, 0);
            volgende_log = klok + 60.0;
            if let Some(op) = opname.as_mut() {
                op.tussenstand()?;
            }
        }
    }
    if let Some(op) = opname.as_mut() {
        op.sluit()?;
    }
    if let Some(w) = audio.as_mut() {
        w.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_klopt() {
        assert_eq!(utc(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(utc(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(utc(951_782_400 + 86_399), (2000, 2, 29, 23, 59, 59));
        assert_eq!(bestandsnaam(951_786_000.5), "iq-20000229T010000Z");
        assert_eq!(iso(951_786_000.25), "2000-02-29T01:00:00.250Z");
    }

    #[test]
    fn json_tekst_escapet() {
        assert_eq!(json_tekst("a\"b\\c\n"), "\"a\\\"b\\\\c\\u000a\"");
    }
}
