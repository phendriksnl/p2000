//! flex-decoder: FLEX-berichten → JSON-regels (de payload voor `p2000/<node>/msg`) op stdout.
//!
//! Vier invoeren:
//!
//! ```text
//! multimon-ng -a FLEX … | flex-decoder --node sdr-test                       # regels van multimon-ng (standaard)
//! flex-decoder --invoer cs16 --node sdr-test < iq-….cs16                     # basisband-IQ van flex-opname (eigen decoder)
//! rtl_sdr -f 169625000 -s 1024000 - | flex-decoder --invoer cu8 --verschuiving 25000   # ruwe RTL-SDR-IQ
//! flex-decoder --invoer json --zenoh tcp/<router>:7447 < meldingen/<dag>.jsonl         # eerder gemaakte JSON-regels
//! ```
//!
//! Met `--zenoh` gaat elk bericht ook naar `p2000/<node>/msg` (zie [`zenoh_uit`]); live (`cu8`) komt er elke minuut
//! een status op `p2000/<node>/status` bij.
//!
//! Bij `cs16`/`cu8` draait de eigen keten: flex-dsp (DSP + symboolklok uit de sync) → flex::frame (FIW, BCH tot 2
//! fouten, BIW/adressen/vectoren, ALN/NUM/TON, groepen). Later: AMQP.
//! Dit programma zendt niets uit: het is een ontvanger.

use flex_decoder::uitvoer;
mod zenoh_uit;

use flex::Bericht;
use flex::dedup::Ontdubbelaar;
use flex::frame::{DATA_BITS, DATA_START, Framelaag, NA_SYNC1};
use flex::multimon::{Fout, parse_regel};
use flex_dsp::framesync::{FrameZoeker, RuweFrame};
use flex_dsp::{C32, IQ_FS, Instelling, Ontvanger};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use zenoh_uit::Zenoh;

const SPS: usize = 16;
const IQ_HIST: usize = 1 << 17;

const HULP: &str = "\
flex-decoder: FLEX-berichten -> JSON-regels (stdout)

Gebruik: flex-decoder [opties] < invoer

  --node NAAM          naam van deze ontvanger in de payload (standaard: sdr)
  --dedup SECONDEN     dubbele meldingen binnen dit venster weglaten (standaard: 0 = uit)
  --invoer SOORT       multimon (regels van multimon-ng -a FLEX, standaard), cs16 (basisband-IQ van
                       flex-opname: int16 LE, 25600 S/s), cu8 (ruwe RTL-SDR-IQ) of json (JSON-regels van
                       flex-decoder; ontbrekende discipline/prio worden aangevuld, --node vervangt de node)
  --zenoh ENDPOINT     berichten ook publiceren op <prefix>/<node>/msg via deze router (bv. tcp/<router>:7447);
                       mag vaker. Live (cu8) ook elke minuut <prefix>/<node>/status
  --prefix PREFIX      Zenoh-prefix (standaard p2000)
  --fs HZ              samplerate bij cu8 (standaard 1024000)
  --verschuiving HZ    plaats van het signaal t.o.v. de afstemfrequentie bij cu8 (standaard 0)
  --start UNIX         tijd van de eerste sample (cs16/cu8 uit een bestand; zie start_unix in de .json);
                       received_at wordt dan start + samplenummer / samplerate in plaats van de klok
  --demod SOORT        klassiek (standaard) of ml (FlexDemodNet via --ml-model, gevolgd door Chase-II)
  --ml-model MAP       map met model.bin + model.json (of model_int8.*); nodig bij --demod ml
  --frames             per frame een regel statistiek naar stderr (cyclus.frame, woorden goed/fout,
                       gecorrigeerde bits, niveau)
";

struct Opties {
    node: String,
    dedup: u64,
    invoer: String,
    fs: u32,
    verschuiving: f64,
    start: Option<f64>,
    demod: String,
    ml_model: Option<PathBuf>,
    frames: bool,
    zenoh: Vec<String>,
    prefix: String,
    node_gezet: bool,
}

fn lees_opties() -> Result<Opties, String> {
    let mut o = Opties {
        node: "sdr".into(),
        dedup: 0,
        invoer: "multimon".into(),
        fs: 1_024_000,
        verschuiving: 0.0,
        start: None,
        demod: "klassiek".into(),
        ml_model: None,
        frames: false,
        zenoh: Vec::new(),
        prefix: "p2000".into(),
        node_gezet: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut waarde = || args.next().ok_or_else(|| format!("{a} mist een waarde"));
        match a.as_str() {
            "--node" => {
                o.node = waarde()?;
                o.node_gezet = true;
            }
            "--zenoh" => o.zenoh.push(waarde()?),
            "--prefix" => o.prefix = waarde()?,
            "--dedup" => o.dedup = waarde()?.parse().map_err(|e| format!("--dedup: {e}"))?,
            "--invoer" => o.invoer = waarde()?,
            "--fs" => o.fs = waarde()?.parse().map_err(|e| format!("--fs: {e}"))?,
            "--verschuiving" => {
                o.verschuiving = waarde()?
                    .parse()
                    .map_err(|e| format!("--verschuiving: {e}"))?
            }
            "--start" => o.start = Some(waarde()?.parse().map_err(|e| format!("--start: {e}"))?),
            "--demod" => o.demod = waarde()?,
            "--ml-model" => o.ml_model = Some(PathBuf::from(waarde()?)),
            "--frames" => o.frames = true,
            "-h" | "--help" => {
                print!("{HULP}");
                std::process::exit(0);
            }
            other => return Err(format!("onbekende optie {other:?}")),
        }
    }
    if !matches!(o.invoer.as_str(), "multimon" | "cs16" | "cu8" | "json") {
        return Err(format!("onbekende invoer {:?}", o.invoer));
    }
    if !matches!(o.demod.as_str(), "klassiek" | "ml") {
        return Err(format!("onbekende --demod {:?} (kies klassiek of ml)", o.demod));
    }
    if o.demod == "ml" && o.ml_model.is_none() {
        return Err("--demod ml vereist --ml-model MAP".into());
    }
    Ok(o)
}

/// Schrijft berichten als JSON-regels, met optionele ontdubbeling.
struct Schrijver {
    node: String,
    decoder: &'static str,
    ontdubbel: Option<Ontdubbelaar>,
    uit: io::StdoutLock<'static>,
    zenoh: Option<Zenoh>,
    geschreven: u64,
}

impl Schrijver {
    fn schrijf(&mut self, b: &Bericht, tijd: SystemTime) -> io::Result<()> {
        if let Some(o) = self.ontdubbel.as_mut()
            && !o.is_nieuw(b, Instant::now())
        {
            return Ok(());
        }
        let p = uitvoer::payload(b, &self.node, tijd, self.decoder);
        self.regel(&p)
    }

    fn regel(&mut self, p: &Value) -> io::Result<()> {
        if let Some(z) = &self.zenoh {
            z.bericht(p);
        }
        self.geschreven += 1;
        writeln!(self.uit, "{p}")?;
        self.uit.flush()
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
    let mut s = Schrijver {
        node: o.node.clone(),
        decoder: if o.invoer == "multimon" {
            "multimon-ng"
        } else {
            "flex-decoder"
        },
        ontdubbel: (o.dedup > 0).then(|| Ontdubbelaar::new(Duration::from_secs(o.dedup))),
        uit: io::stdout().lock(),
        zenoh: None,
        geschreven: 0,
    };
    if !o.zenoh.is_empty() {
        match Zenoh::open(&o.zenoh, &o.prefix) {
            Ok(z) => s.zenoh = Some(z),
            Err(e) => {
                eprintln!("flex-decoder: {e}");
                std::process::exit(1);
            }
        }
    }
    let r = match o.invoer.as_str() {
        "multimon" => multimon(&mut s),
        "json" => json_regels(&o, &mut s),
        _ => iq(&o, &mut s),
    };
    if let Some(z) = s.zenoh.take() {
        z.sluit();
    }
    if let Err(e) = r
        && e.kind() != io::ErrorKind::BrokenPipe
    {
        eprintln!("flex-decoder: {e}");
        std::process::exit(1);
    }
}

fn multimon(s: &mut Schrijver) -> io::Result<()> {
    for regel in io::stdin().lock().lines() {
        let regel = regel?;
        match parse_regel(&regel) {
            Ok(b) => s.schrijf(&b, SystemTime::now())?,
            Err(Fout::GeenFlex) => {} // andere uitvoer van multimon-ng
            Err(e) => eprintln!("overgeslagen ({e}): {regel}"),
        }
    }
    Ok(())
}

/// JSON-regels opnieuw uitsturen (bv. een dag uit `meldingen/` naar Zenoh). Ontbrekende `discipline`/`prio`
/// (oudere regels) worden aangevuld.
fn json_regels(o: &Opties, s: &mut Schrijver) -> io::Result<()> {
    for regel in io::stdin().lock().lines() {
        let regel = regel?;
        let mut p: Value = match serde_json::from_str(&regel) {
            Ok(v @ Value::Object(_)) => v,
            _ => {
                eprintln!("overgeslagen: geen JSON-object");
                continue;
            }
        };
        if o.node_gezet {
            p["node"] = json!(o.node);
        }
        if p.get("discipline").is_none() || p.get("prio").is_none() {
            let (d, pr) = p2000_model::classify(p["msg"].as_str().unwrap_or_default());
            p["discipline"] = json!(d);
            p["prio"] = json!(pr.as_str());
        }
        s.regel(&p)?;
    }
    Ok(())
}

/// Eigen keten: IQ → frames → berichten.
fn iq(o: &Opties, s: &mut Schrijver) -> io::Result<()> {
    let mut ontvanger = if o.invoer == "cu8" {
        Some(
            Ontvanger::new(Instelling {
                fs_in: o.fs,
                verschuiving_hz: o.verschuiving,
            })
            .map_err(io::Error::other)?,
        )
    } else {
        None
    };
    let mut zoeker = FrameZoeker::new();
    let ml_model = if o.demod == "ml" {
        let pad = o.ml_model.as_deref().ok_or_else(|| io::Error::other("--ml-model ontbreekt"))?;
        let m = flex_ml::Model::laad_map(pad).map_err(io::Error::other)?;
        eprintln!("flex-decoder: ML-demodulator geladen (kanalen={}, sps={})", m.kanalen, m.sps);
        Some(m)
    } else {
        None
    };
    let mut iq_hist = if ml_model.is_some() {
        vec![C32::NUL; IQ_HIST]
    } else {
        Vec::new()
    };
    let mut iq_totaal = 0u64;
    let mut laag = Framelaag::new();
    let mut frames: Vec<RuweFrame> = Vec::new();
    let mut basis: Vec<C32> = Vec::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut rest: Vec<u8> = Vec::new();
    let mut stdin = io::stdin().lock();
    let mut totaal = Totaal::default();
    let live = o.start.is_none() && o.invoer == "cu8";
    let mut status_tijd: Option<Instant> = None;
    loop {
        let n = match stdin.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        basis.clear();
        if let Some(ont) = ontvanger.as_mut() {
            basis.extend_from_slice(ont.verwerk_cu8(&buf[..n]).iq);
        } else {
            rest.extend_from_slice(&buf[..n]);
            let heel = rest.len() / 4 * 4;
            for c in rest[..heel].as_chunks::<4>().0 {
                let i = i16::from_le_bytes([c[0], c[1]]) as f32 / 16_384.0;
                let q = i16::from_le_bytes([c[2], c[3]]) as f32 / 16_384.0;
                basis.push(C32::new(i, q));
            }
            rest.drain(..heel);
        }
        if !iq_hist.is_empty() {
            for &c in &basis {
                iq_hist[(iq_totaal as usize) & (IQ_HIST - 1)] = c;
                iq_totaal += 1;
            }
        }
        frames.clear();
        zoeker.verwerk(&basis, &mut frames);
        for f in &frames {
            let mut zacht_ml: Option<Vec<f32>> = None;
            if let Some(m) = ml_model.as_ref()
                && f.zacht.len() >= NA_SYNC1
                && let Some(start) = f.sample.checked_add((DATA_START * SPS + 1) as u64)
            {
                let n_samp = DATA_BITS * SPS;
                if let Some(eind) = start.checked_add(n_samp as u64)
                    && eind <= iq_totaal
                    && iq_totaal - start <= IQ_HIST as u64
                {
                    let mut iq = Vec::with_capacity(n_samp);
                    for k in start..eind {
                        let c = iq_hist[(k as usize) & (IQ_HIST - 1)];
                        let im = if f.omgekeerd { -c.im } else { c.im };
                        iq.push((c.re, im));
                    }
                    let logits = m.verwerk(&iq);
                    if logits.len() == DATA_BITS {
                        let mut z = f.zacht.clone();
                        z[DATA_START..NA_SYNC1].copy_from_slice(&logits);
                        zacht_ml = Some(z);
                    }
                }
            }
            let zacht_ref = zacht_ml.as_deref().unwrap_or(&f.zacht);
            let u = laag.verwerk(f.code, zacht_ref);
            let tijd = match o.start {
                Some(t) => UNIX_EPOCH + Duration::from_secs_f64(t + f.sample as f64 / IQ_FS as f64),
                None => SystemTime::now(),
            };
            totaal.tel(&u);
            if o.frames {
                let cf = u
                    .fiw
                    .map(|x| format!("{:02}.{:03}", x.cyclus, x.frame))
                    .unwrap_or_else(|| "--.---".into());
                eprintln!(
                    "frame {cf} code {:04x}{} fase {:2} niveau {:5.0} Hz woorden {}/{} gecorrigeerd {} berichten {} kapot {} idle-blokken {:?} velden {:?}",
                    f.code,
                    if f.omgekeerd { " (omgekeerd)" } else { "" },
                    f.fase,
                    f.niveau,
                    u.woorden_goed,
                    u.woorden_goed + u.woorden_fout,
                    u.bits_gecorrigeerd,
                    u.berichten.len(),
                    u.berichten_kapot,
                    u.idle_blokken,
                    u.velden
                );
            }
            for b in &u.berichten {
                s.schrijf(b, tijd)?;
            }
        }
        if live && status_tijd.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            status_tijd = Some(Instant::now());
            if let Some(z) = &s.zenoh {
                z.status(&o.node, &status(o, s, &totaal));
            }
        }
    }
    if o.frames {
        eprintln!(
            "totaal: {} syncs, {} met FIW, {} berichten, {} kapot, woorden {}/{} goed, {} bits gecorrigeerd",
            totaal.syncs,
            totaal.fiw,
            totaal.berichten,
            totaal.kapot,
            totaal.goed,
            totaal.goed + totaal.fout,
            totaal.bits
        );
    }
    Ok(())
}

/// Status in de vorm van p2000coremp135 (`p2000/<node>/status`), voor `/api/nodes` van p2000-web.
fn status(o: &Opties, s: &Schrijver, t: &Totaal) -> Value {
    json!({
        "node": o.node,
        "serial_connected": true,
        "messages_total": s.geschreven,
        "updated_at": uitvoer::rfc3339_utc(SystemTime::now()),
        "decoder": { "soort": "flex-decoder", "invoer": o.invoer, "demod": o.demod },
        "frames": { "syncs": t.syncs, "fiw": t.fiw, "woorden_goed": t.goed, "woorden_fout": t.fout },
    })
}

#[derive(Default)]
struct Totaal {
    syncs: u64,
    fiw: u64,
    berichten: u64,
    kapot: u64,
    goed: u64,
    fout: u64,
    bits: u64,
}

impl Totaal {
    fn tel(&mut self, u: &flex::frame::FrameUitslag) {
        self.syncs += 1;
        self.fiw += u64::from(u.fiw.is_some());
        self.berichten += u.berichten.len() as u64;
        self.kapot += u.berichten_kapot as u64;
        self.goed += u.woorden_goed as u64;
        self.fout += u.woorden_fout as u64;
        self.bits += u64::from(u.bits_gecorrigeerd);
    }
}
