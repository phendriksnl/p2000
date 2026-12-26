//! Veiligheidsregio van een melding, zoals andere P2000-sites filteren (Friesland, Zaanstreek-Waterland, ...).
//!
//! Heuristiek, in volgorde:
//! 1. een woonplaats in de tekst (CBS-woonplaatsen, [`regio_data`](crate::regio_data)): waar het incident is;
//! 2. het eenheidsnummer van de ambulance (`13162`, `AMBU 17116`, `: 15115`): de eerste twee cijfers zijn het
//!    regionummer; ook gebruikt om dubbele plaatsnamen (Bergen, Hengelo) te kiezen.
//!
//! Capcodes zelf helpen weinig: veel meldingen gaan via gedeelde meldkamer-capcodes (2029xxx).

use crate::regio_data::{REGIOS, WOONPLAATSEN};

/// Weergavenaam van regio `n` (1-25). Bij het CBS heten 21 en 22 allebei "Oost-Brabant".
pub fn naam(n: u8) -> &'static str {
    match n {
        20 => "Midden- en West-Brabant",
        21 => "Brabant-Noord",
        22 => "Brabant-Zuidoost",
        23 => "Noord- en Midden-Limburg",
        _ => REGIOS.iter().find(|r| r.0 == n).map_or("onbekend", |r| r.1),
    }
}

/// Regionummer bij een regionaam uit een andere bron (capcode.nl schrijft o.a. "Brabant Noord", "Limburg Noord",
/// "Zuid-Holland Zuid", "Hollands Midden"); `None` voor "Landelijk", "Onbekend" e.d.
pub fn uit_naam(naam: &str) -> Option<u8> {
    let schoon = |s: &str| s.to_lowercase().replace(['-', ' '], "");
    let n = schoon(naam);
    let extra: [(&str, u8); 5] = [("brabantzuidoost", 22), ("limburgnoord", 23), ("limburgzuid", 24), ("fryslân", 2), ("noordhollandnoord", 10)];
    extra.iter().find(|(e, _)| *e == n).map(|e| e.1).or_else(|| {
        REGIOS.iter().map(|r| r.0).find(|nr| schoon(naam_van(*nr)) == n || schoon(REGIOS[*nr as usize - 1].1) == n)
    })
}

fn naam_van(n: u8) -> &'static str {
    naam(n)
}

/// Alle regio's (nummer, weergavenaam), op nummer.
pub fn alle() -> impl Iterator<Item = (u8, &'static str)> {
    REGIOS.iter().map(|r| (r.0, naam(r.0)))
}

/// Woorden die ook een woonplaats zijn, maar in P2000-teksten iets anders betekenen.
const GEEN_PLAATS: [&str; 6] = ["rit", "bon", "dia", "ambu", "prio", "brand"];

fn kaal(w: &str) -> &str {
    w.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
}

fn plaats_regios(naam: &str) -> Option<&'static [u8]> {
    let l = naam.to_lowercase();
    if GEEN_PLAATS.contains(&l.as_str()) {
        return None;
    }
    let zoek = |n: &str| WOONPLAATSEN.binary_search_by(|(p, _)| (*p).cmp(n)).ok().map(|i| WOONPLAATSEN[i].1);
    // Meldkamerafkortingen: `Nieuwerkerk ad IJssel`, `Alphen a/d Rijn`
    let woorden: Vec<&str> = l.split(' ').collect();
    if woorden.len() > 2 && woorden[1..woorden.len() - 1].iter().any(|w| matches!(*w, "ad" | "a/d" | "a.d.")) {
        for voluit in ["aan den", "aan de"] {
            let n = woorden.iter().map(|w| if matches!(*w, "ad" | "a/d" | "a.d.") { voluit } else { w }).collect::<Vec<_>>();
            if let Some(r) = zoek(&n.join(" ")) {
                return Some(r);
            }
        }
    }
    zoek(&l)
}

/// Provincie-achtervoegsel achter een plaatsnaam (`Oosterhout NB`, `Katwijk ZH`) -> regio's in die provincie.
fn provincie(w: &str) -> Option<&'static [u8]> {
    Some(match w.to_uppercase().trim_matches('.') {
        "GR" => &[1],
        "FR" => &[2],
        "DR" => &[3],
        "OV" => &[4, 5],
        "GLD" | "GE" => &[6, 7, 8],
        "UT" => &[9],
        "NH" => &[10, 11, 12, 13, 14],
        "ZH" => &[15, 16, 17, 18],
        "ZL" | "ZE" => &[19],
        "NB" => &[20, 21, 22],
        "L" | "LB" | "LI" => &[23, 24],
        "FL" => &[25],
        _ => return None,
    })
}

/// Regio's van woonplaatsen in de tekst. Alleen woorden met een hoofdletter (P2000 schrijft plaatsen als
/// `Leeuwarden` of `LEIDEN`); langste naam eerst (`Koog aan de Zaan`, `Oosterhout NB` -> `Oosterhout`).
/// Is `code` een meldkamerafkorting van `naam`: zelfde eerste letter en de letters in volgorde
/// (`NWKKIJ` van Nieuwerkerk ad IJssel, `SGRAVH` van 's-Gravenhage)?
fn afkorting(code: &str, naam: &str) -> bool {
    let letters: Vec<char> = naam.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_uppercase).collect();
    let mut rest = letters.iter();
    letters.first() == code.chars().next().as_ref() && code.chars().all(|c| rest.any(|l| *l == c))
}

/// Per gevonden plaats: naam (kleine letters), regio's en of het er verdacht uitziet: na een tussenvoegsel
/// (`Dirk van den Broek`: achternaam) of beginnend met een lidwoord (`De Tuinen`: gebouw/winkelcentrum).
fn plaatsen(tekst: &str) -> Vec<(String, Vec<u8>, bool)> {
    let w: Vec<&str> = tekst.split_whitespace().map(kaal).collect();
    let mut uit = Vec::new();
    let mut i = 0;
    while i < w.len() {
        let mut stap = 1;
        if w[i].starts_with(|c: char| c.is_uppercase() || c == '\'') {
            for n in (1..=4.min(w.len() - i)).rev() {
                let naam = w[i..i + n].join(" ");
                if let Some(r) = plaats_regios(&naam) {
                    // Gevolgd door een meldkamer-plaatscode die er niet mee begint: dan was het de straat
                    // (`Noordeinde SGRAVH`, `Linde NAALDW`); wel goed: `Ridderkerk RIDDKK`
                    if let Some(code) = w.get(i + n).filter(|c| c.len() == 6 && c.bytes().all(|b| b.is_ascii_uppercase())) {
                        if !afkorting(code, &naam) {
                            break;
                        }
                    }
                    let mut r = r.to_vec();
                    if let Some(p) = w.get(i + n).and_then(|v| provincie(v)) {
                        if r.iter().any(|x| p.contains(x)) {
                            r.retain(|x| p.contains(x));
                        }
                    }
                    let naam = naam.to_lowercase();
                    let verdacht = ["de ", "het ", "'t "].iter().any(|l| naam.starts_with(l))
                        || i.checked_sub(1).is_some_and(|j| matches!(w[j], "van" | "der" | "den" | "de" | "ter" | "ten"));
                    uit.push((naam, r, verdacht));
                    stap = n;
                    break;
                }
            }
        }
        i += stap;
    }
    uit
}

/// Regionummer uit een ambulance-eenheid: een los getal van 5 cijfers dat met 01-25 begint, niet na `rit`/`bon`.
fn eenheid(tekst: &str) -> Option<u8> {
    let w: Vec<&str> = tekst.split_whitespace().collect();
    w.iter().enumerate().find_map(|(i, t)| {
        let t = t.trim_end_matches(',');
        let vorige = i.checked_sub(1).map(|j| w[j].trim_end_matches(':').to_lowercase());
        if t.len() != 5 || !t.bytes().all(|b| b.is_ascii_digit()) || matches!(vorige.as_deref(), Some("rit" | "bon")) {
            return None;
        }
        let n: u8 = t[..2].parse().ok()?;
        (1..=25).contains(&n).then_some(n)
    })
}

/// Woorden in hoofdletters die geen plaatscode zijn.
const GEEN_CODE: [&str; 16] = [
    "AMBU", "BRAND", "PRIO", "SPOED", "TEST", "GRIP", "LETSEL", "BRANDW", "AMBUL", "TESTOP", "INZET", "RAPID", "REGIO", "CONTACT",
    "EINDE", "MEDIC",
];

/// Meldkamer-plaatscode (`SGRAVH`, `NAALDW`, `NOOTDP`) → woonplaats (kleine letters, zoals in de CBS-lijst).
/// Een code die zelf een plaatsnaam is (`LEIDEN`) telt ook. Anders moet `regio` bekend zijn (uit het eenheidsnummer),
/// en moet er in die regio precies één woonplaats zijn waar de code een afkorting van is (of één die ermee begint).
pub fn plaatscode(tekst: &str, regio: Option<u8>) -> Option<String> {
    plaatscode_op(tekst, regio).map(|p| p.1)
}

/// Plaatscode met de straat ervoor, in het meldkamerformaat `<prio> <straat> <PLAATSCODE> : <eenheid>`
/// (`A1 Klaproosveld SGRAVH : 15115` → ("'s-gravenhage", Some("Klaproosveld"))).
pub fn plaatscode_met_straat(tekst: &str, regio: Option<u8>) -> Option<(String, Option<String>)> {
    let (i, plaats) = plaatscode_op(tekst, regio)?;
    let w: Vec<&str> = tekst.split_whitespace().collect();
    let mut begin = i;
    while begin > 0 {
        let v = kaal(w[begin - 1]);
        let stop = v.is_empty()
            || v.chars().any(|c| c.is_ascii_digit())
            || w[begin - 1].starts_with('(')
            || w[begin - 1].ends_with(')')
            || matches!(v, "A0" | "A1" | "A2" | "B" | "B1" | "B2" | "P" | "Prio" | "AMBU" | "Ambu" | "DIA" | "dia" | "ja");
        if stop {
            break;
        }
        begin -= 1;
    }
    let straat = (begin < i).then(|| w[begin..i].iter().map(|s| kaal(s)).collect::<Vec<_>>().join(" "));
    Some((plaats, straat))
}

/// Index van het woord en de woonplaats.
fn plaatscode_op(tekst: &str, regio: Option<u8>) -> Option<(usize, String)> {
    for (i, w) in tekst.split_whitespace().map(kaal).enumerate() {
        if !(5..=7).contains(&w.len()) || !w.bytes().all(|b| b.is_ascii_uppercase()) || GEEN_CODE.contains(&w) {
            continue;
        }
        if let Some(r) = plaats_regios(w) {
            if regio.is_none_or(|g| r.contains(&g)) {
                return Some((i, w.to_lowercase()));
            }
            continue;
        }
        let Some(g) = regio else { continue };
        // Provincie achteraan (`RIJSZH` = Rijswijk ZH, `KATWZH`): zonder die twee letters zoeken
        let met_provincie = matches!(w.len(), 6 | 7) && provincie(&w[w.len() - 2..]).is_some();
        let code = if met_provincie { &w[..w.len() - 2] } else { w };
        let mut kandidaten: Vec<&str> =
            WOONPLAATSEN.iter().filter(|(n, r)| r.contains(&g) && afkorting(code, n)).map(|(n, _)| *n).collect();
        // Met provincie erachter is het juist een plaatsnaam die vaker voorkomt (Zevenhuizen ZH én in Groningen)
        if met_provincie && kandidaten.iter().any(|n| plaats_regios(n).is_some_and(|r| r.len() > 1)) {
            kandidaten.retain(|n| plaats_regios(n).is_some_and(|r| r.len() > 1));
        }
        let mut begint: Vec<&str> = kandidaten
            .iter()
            .copied()
            .filter(|n| n.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_uppercase).take(3).eq(code.chars().take(3)))
            .collect();
        // Twijfel (`ROTTDM`: Rotterdam of Hoogvliet Rotterdam): de kortste die met dezelfde letters begint
        begint.sort_by_key(|n| n.len());
        match (kandidaten.as_slice(), begint.first()) {
            ([n], _) | (_, Some(n)) => return Some((i, n.to_string())),
            _ => {}
        }
    }
    None
}

/// De woonplaats in de tekst (de laatste eenduidige, niet verdacht), in kleine letters; om grof te kunnen
/// lokaliseren als er geen adres in staat (`A2 Almkerk rit: 195460`).
pub fn plaatsnaam(tekst: &str) -> Option<String> {
    plaatsen(tekst).into_iter().rev().find(|(_, r, verdacht)| r.len() == 1 && !verdacht).map(|(n, _, _)| n)
}

/// Veiligheidsregio (1-25) van een melding, of `None` als de tekst er niets over zegt.
pub fn regio(tekst: &str) -> Option<u8> {
    // Regionaam voluit (`proefalarm Veiligheidsregio Hollands Midden`)
    let klein = tekst.to_lowercase().replace('-', " ");
    if let Some((n, _)) = alle().find(|(_, nm)| klein.contains(&format!("veiligheidsregio {}", nm.to_lowercase().replace('-', " ")))) {
        return Some(n);
    }
    // Expliciet: `// REGIO 09`, `/ Regio 17`
    let w: Vec<&str> = tekst.split_whitespace().collect();
    if let Some(n) = w.windows(2).find_map(|p| {
        (p[0].eq_ignore_ascii_case("regio") && p[1].len() == 2).then(|| p[1].parse::<u8>().ok()).flatten()
    }) {
        if (1..=25).contains(&n) {
            return Some(n);
        }
    }
    let eenheid = eenheid(tekst);
    let plaatsen = plaatsen(tekst);
    // Eenduidige plaats: de laatste (na de straat; eerder in de tekst staat soms een ziekenhuis of station).
    // Een verdachte plaats die het eenheidsnummer tegenspreekt telt niet (`Dirk van den Broek` in Naaldwijk).
    if let Some((_, r, _)) = plaatsen
        .iter()
        .rev()
        .filter(|(_, r, _)| r.len() == 1)
        .find(|(_, r, verdacht)| !(*verdacht && eenheid.is_some_and(|e| e != r[0])))
    {
        return Some(r[0]);
    }
    // Dubbele plaatsnaam: kiezen met het eenheidsnummer
    if let Some(e) = eenheid.filter(|e| plaatsen.iter().any(|(_, r, _)| r.contains(e))) {
        return Some(e);
    }
    eenheid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regios() {
        assert_eq!(regio("A1 13162 Van Ostadestraat 1072 Amsterdam 107529"), Some(13));
        assert_eq!(regio("A1 11128 Rit 166080 Nienke van Hichtumstraat Zaandam"), Some(11));
        assert_eq!(regio("A1 11130 Rit 166074 Plesmanweg Beverwijk"), Some(12)); // plaats, niet de eenheid
        assert_eq!(regio("A2 Gladiator NDWKHT : 16180"), Some(16));
        assert_eq!(regio("A1 Klaproosveld SGRAVH : 15115"), Some(15));
        assert_eq!(regio("A2 Almkerk rit: 195460"), Some(20));
        assert_eq!(regio("A2 Ambu 07111 Ass. Pol. Arnhem Rit 339314"), Some(7));
        assert_eq!(regio("P 2 BNN-01 Liftopsluiting Stephensonstraat Groningen 011833"), Some(1));
        assert_eq!(regio("A1 Rit 12345 Leeuwarden"), Some(2));
        assert_eq!(regio("Prio 1 Hoge Rijndijk LEIDEN Ongeval wegvervoer letsel"), Some(16));
        assert_eq!(regio("A1 11130 Rit 163628 HA De Plataan Lagendijk Koog aan de Zaan"), Some(11));
        assert_eq!(regio("A2 (DIA: ja) AMBU 18197 Smidsweg 3295BV 's-Gravendeel SGRAVD bon 171420"), Some(18));
        assert_eq!(regio("A1 AMBU 17139 Burg Van Heugtenlaan 2911HA Nieuwerkerk ad IJssel NWKKIJ bon 171296"), Some(16)); // Zuidplas, ambulance uit 17
        assert_eq!(regio("A1 Oosterhout NB rit: 195452"), Some(20));
        assert_eq!(regio("P 2 BDH-02 BR afval Biltpad Katwijk ZH 161730"), Some(16));
        assert_eq!(regio("Wekelijks proefalarm Veiligheidsregio Hollands Midden."), Some(16));
        assert_eq!(regio("A1 Dirk van den Broek De Tuinen NAALDW : 15345"), Some(15));
        assert_eq!(regio("P 2 BNN-02 CO-melder Waaxenserweg Lollum 026032 025793"), Some(2));
        assert_eq!(regio("B2 Linde NAALDW : (medium care) 15225"), Some(15));
        assert_eq!(regio("A1 Noordeinde SGRAVH : 15117"), Some(15));
        assert_eq!(regio("A1 AMBU 18196 Vlietplein 2986GK Ridderkerk RIDDKK bon 171400"), Some(17));
        assert_eq!(regio("A0 (MMT) 13991 Rooseveltlaan 3527 Utrecht 107491 // REGIO 09"), Some(9));
        assert_eq!(regio("A1 Beethovenlaan LEIDEN Directe inzet 16183"), Some(16));
        assert_eq!(regio("TESTOPROEP MOB"), None);
        assert_eq!(plaatsnaam("A2 Almkerk rit: 195460").as_deref(), Some("almkerk"));
        for (t, plek) in [
            ("A1 Klaproosveld SGRAVH : 15115", "'s-gravenhage"),
            ("A2 Operatie Mannahof NOOTDP : 15117", "nootdorp"),
            ("A1 Marco Polorede ZOETMR : 15123", "zoetermeer"),
            ("A2 Gladiator NDWKHT : 16180", "noordwijkerhout"),
            ("B2 Linde NAALDW : (medium care) 15225", "naaldwijk"),
            ("A1 Burgemeester Meijboomstraat RIJNBG : 16187", "rijnsburg"),
            ("A2 Poorthuisstraat BERGAB : 16152", "bergambacht"),
            ("A2 Haagse Schouwweg LEIDEN : 16187", "leiden"),
            ("A1 AMBU 17116 Kopenhagenstraat 3067DE Rotterdam ROTTDM bon 171421", "rotterdam"),
            ("A1 Van Vredenburchweg RIJSZH : 15130", "rijswijk"),
            ("A2 Kerkstraat KATWZH : 16140", "katwijk"),
            ("A1 Dorpsstraat ZEVHZH : 16151", "zevenhuizen"),
        ] {
            assert_eq!(plaatscode(t, regio(t)).as_deref(), Some(plek), "{t}");
        }
        assert_eq!(plaatscode("TESTOPROEP MOB", None), None);
        let t = "A1 Klaproosveld SGRAVH : 15115";
        assert_eq!(plaatscode_met_straat(t, regio(t)), Some(("'s-gravenhage".into(), Some("Klaproosveld".into()))));
        let t = "A2 (DIA: ja) Operatie Mannahof NOOTDP : 15117";
        assert_eq!(plaatscode_met_straat(t, regio(t)), Some(("nootdorp".into(), Some("Operatie Mannahof".into()))));
        assert_eq!(plaatscode("A1 Klaproosveld SGRAVH", None), None); // zonder regio niet raden
        assert_eq!(plaatscode("Graag CONTACT opnemen met MKA", Some(2)), None); // geen code (gaf Lemmer)
        assert_eq!(plaatsnaam("A1 Dirk van den Broek De Tuinen NAALDW : 15345"), None);
        assert_eq!(regio("Bel OC 320753"), None);
        assert_eq!(naam(2), "Friesland");
        for (n, r) in [("Brabant Noord", 21), ("Brabant-Noord", 21), ("Brabant Zuid-Oost", 22), ("Limburg Noord", 23), ("Limburg Zuid", 24),
            ("Zuid-Holland Zuid", 18), ("Hollands Midden", 16), ("Gelderland Midden", 7), ("Noord-Holland Noord", 10), ("Midden- en West-Brabant", 20),
            ("Gooi en Vechtstreek", 14), ("IJsselland", 4)] {
            assert_eq!(uit_naam(n), Some(r), "{n}");
        }
        assert_eq!(uit_naam("Landelijk"), None);
        assert_eq!(uit_naam("Onbekend"), None);
        assert_eq!(naam(22), "Brabant-Zuidoost");
        assert_eq!(alle().count(), 25);
    }
}
