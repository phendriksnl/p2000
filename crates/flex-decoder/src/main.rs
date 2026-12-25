//! flex-decoder, fase 1: leest `multimon-ng -a FLEX`-regels op stdin en schrijft per
//! bericht één JSON-regel (de payload voor `p2000/<node>/msg`) naar stdout.
//!
//! ```text
//! rtl_fm -f 169.65M -M fm -s 22050 -g 40 - \
//!   | multimon-ng -a FLEX -t raw - \
//!   | flex-decoder --node sdr-test
//! ```
//!
//! Later in dezelfde binary: eigen DSP (geen multimon-ng meer), Zenoh en AMQP.
//! Dit programma zendt niets uit: het is een ontvanger.

mod uitvoer;

use flex::dedup::Ontdubbelaar;
use flex::multimon::{Fout, parse_regel};
use std::io::{self, BufRead, Write};
use std::time::{Duration, Instant, SystemTime};

const HULP: &str = "\
flex-decoder: multimon-ng FLEX-regels (stdin) -> JSON-regels (stdout)

Gebruik: flex-decoder [--node NAAM] [--dedup SECONDEN]

  --node NAAM        naam van deze ontvanger in de payload (standaard: sdr)
  --dedup SECONDEN   dubbele meldingen binnen dit venster weglaten (standaard: 0 = uit)
";

fn main() -> io::Result<()> {
    let mut node = String::from("sdr");
    let mut dedup = 0u64;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--node" => node = args.next().unwrap_or(node),
            "--dedup" => dedup = args.next().and_then(|s| s.parse().ok()).unwrap_or(0),
            "-h" | "--help" => {
                print!("{HULP}");
                return Ok(());
            }
            other => {
                eprintln!("onbekende optie {other:?}\n\n{HULP}");
                std::process::exit(2);
            }
        }
    }

    let mut ontdubbel = (dedup > 0).then(|| Ontdubbelaar::new(Duration::from_secs(dedup)));
    let stdin = io::stdin();
    let mut uit = io::stdout().lock();
    for regel in stdin.lock().lines() {
        let regel = regel?;
        match parse_regel(&regel) {
            Ok(b) => {
                if let Some(o) = ontdubbel.as_mut()
                    && !o.is_nieuw(&b, Instant::now())
                {
                    continue;
                }
                let p = uitvoer::payload(&b, &node, SystemTime::now());
                writeln!(uit, "{p}")?;
                uit.flush()?;
            }
            Err(Fout::GeenFlex) => {} // andere uitvoer van multimon-ng
            Err(e) => eprintln!("overgeslagen ({e}): {regel}"),
        }
    }
    Ok(())
}
