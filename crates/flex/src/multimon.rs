//! Parser voor de FLEX-regels van `multimon-ng -a FLEX`.
//!
//! Vorm (pipe-gescheiden, zoals in de eigen logs gezien):
//!
//! ```text
//! FLEX|2025-12-14 17:35:35|1600/2/K/A|07.127|000726112|ALN|A1 Teststad 123456
//! ^    ^                   ^          ^      ^         ^   ^
//! |    tijd (lokaal)       bps/niv/   cyclus capcodes  type tekst (mag '|' bevatten)
//! |                        frag/fase  .frame (spatie-gescheiden)
//! prefix
//! ```

use crate::{Bericht, BerichtType, Capcode, Fase, Fragment, Snelheid};

/// Waarom een regel niet gelezen kon worden.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fout {
    GeenFlex,
    TeWeinigVelden(usize),
    Snelheid(String),
    CyclusFrame(String),
    Capcode(String),
}

impl std::fmt::Display for Fout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fout::GeenFlex => write!(f, "regel begint niet met FLEX|"),
            Fout::TeWeinigVelden(n) => write!(f, "te weinig velden ({n}, verwacht 7)"),
            Fout::Snelheid(s) => write!(f, "onbekend snelheidsveld {s:?}"),
            Fout::CyclusFrame(s) => write!(f, "onbekend cyclus.frame {s:?}"),
            Fout::Capcode(s) => write!(f, "ongeldige capcode {s:?}"),
        }
    }
}

impl std::error::Error for Fout {}

/// Lees één regel. Regels die niet met `FLEX|` beginnen geven [`Fout::GeenFlex`];
/// de aanroeper kan die stil overslaan (multimon-ng print ook andere regels).
pub fn parse_regel(regel: &str) -> Result<Bericht, Fout> {
    let regel = regel.trim_end_matches(['\r', '\n']);
    let rest = regel.strip_prefix("FLEX|").ok_or(Fout::GeenFlex)?;
    // De tekst is het laatste veld en mag zelf '|' bevatten: hooguit 6 splitsingen.
    let velden: Vec<&str> = rest.splitn(6, '|').collect();
    if velden.len() < 6 {
        return Err(Fout::TeWeinigVelden(velden.len() + 1));
    }
    let [tijd, modus, cf, caps, soort, tekst] = [
        velden[0], velden[1], velden[2], velden[3], velden[4], velden[5],
    ];

    let (snelheid, fragment, fase) =
        parse_modus(modus).ok_or_else(|| Fout::Snelheid(modus.to_owned()))?;
    let (cyclus, frame) = parse_cyclus_frame(cf).ok_or_else(|| Fout::CyclusFrame(cf.to_owned()))?;
    let capcodes = caps
        .split_whitespace()
        .map(|c| {
            c.parse::<u32>()
                .map(Capcode)
                .map_err(|_| Fout::Capcode(c.to_owned()))
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(Bericht {
        bron_tijd: Some(tijd.to_owned()).filter(|t| !t.is_empty()),
        snelheid,
        fase,
        fragment,
        cyclus,
        frame,
        capcodes,
        soort: BerichtType::uit_code(soort),
        tekst: tekst.trim().to_owned(),
    })
}

/// `1600/2/K/A` -> (snelheid, fragment, fase)
fn parse_modus(s: &str) -> Option<(Snelheid, Fragment, Fase)> {
    let mut delen = s.split('/');
    let bps = delen.next()?.parse().ok()?;
    let niveaus = delen.next()?.parse().ok()?;
    let frag = delen.next()?.chars().next()?;
    let fase = match delen.next()? {
        "A" => Fase::A,
        "B" => Fase::B,
        "C" => Fase::C,
        "D" => Fase::D,
        _ => return None,
    };
    Some((
        Snelheid::uit_bps_niveaus(bps, niveaus)?,
        Fragment::uit_letter(frag),
        fase,
    ))
}

/// `07.127` -> (7, 127)
fn parse_cyclus_frame(s: &str) -> Option<(u8, u8)> {
    let (c, f) = s.split_once('.')?;
    let (c, f): (u8, u8) = (c.parse().ok()?, f.parse().ok()?);
    (c <= 14 && f <= 127).then_some((c, f))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Verzonnen voorbeelden in het echte multimon-ng-formaat (geen echte meldingen).
    const EEN: &str = "FLEX|2025-12-14 17:35:35|1600/2/K/A|07.127|000726112|ALN|A1 Teststad 123456";
    const DRIE: &str = "FLEX|2025-12-14 17:32:01|1600/2/K/A|08.010|002029592 000120112 000120399|ALN|A2 (DIA) Voorbeeldweg Teststad 654321";

    #[test]
    fn leest_een_regel_met_een_capcode() {
        let b = parse_regel(EEN).unwrap();
        assert_eq!(b.bron_tijd.as_deref(), Some("2025-12-14 17:35:35"));
        assert_eq!(b.snelheid, Snelheid::B1600F2);
        assert_eq!(b.fragment, Fragment::Compleet);
        assert_eq!(b.fase, Fase::A);
        assert_eq!((b.cyclus, b.frame), (7, 127));
        assert_eq!(b.capcodes, vec![Capcode(726112)]);
        assert_eq!(b.soort, BerichtType::Alfanumeriek);
        assert_eq!(b.tekst, "A1 Teststad 123456");
    }

    #[test]
    fn leest_meerdere_capcodes() {
        let b = parse_regel(DRIE).unwrap();
        assert_eq!(
            b.capcodes,
            vec![Capcode(2029592), Capcode(120112), Capcode(120399)]
        );
        assert_eq!(b.capcodes[1].to_string(), "0120112");
    }

    #[test]
    fn tekst_met_pipe_blijft_heel() {
        let b =
            parse_regel("FLEX|2025-12-14 18:00:00|1600/2/K/A|01.002|001234567|ALN|a|b").unwrap();
        assert_eq!(b.tekst, "a|b");
    }

    #[test]
    fn lege_tekst_mag() {
        let b = parse_regel("FLEX|2025-12-14 18:00:00|1600/2/K/A|01.002|001234567|TON|").unwrap();
        assert_eq!(b.soort, BerichtType::Toon);
        assert!(b.tekst.is_empty());
    }

    #[test]
    fn andere_regels_worden_herkend() {
        assert_eq!(parse_regel("multimon-ng 1.3.1"), Err(Fout::GeenFlex));
        assert!(matches!(
            parse_regel("FLEX|x|y"),
            Err(Fout::TeWeinigVelden(_))
        ));
        assert!(matches!(
            parse_regel("FLEX|t|1600/2/K/A|99.000|1|ALN|x"),
            Err(Fout::CyclusFrame(_))
        ));
    }
}
