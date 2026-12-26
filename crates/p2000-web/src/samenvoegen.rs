//! Verminkte of afgekapte kopieën van hetzelfde P2000-bericht herkennen, zodat ze één melding worden.
//!
//! Hetzelfde bericht komt soms twee keer binnen: één keer schoon en één keer met bitfouten (`Let? Haagweg`) of met een
//! afgekapt begin of eind. Exact gelijke teksten voegt `db::ingest` al samen; dit vangt de rest. Bewust streng: twee
//! opeenvolgende ritten (`rit: 206284` en `rit: 206285`) lijken voor 95% op elkaar maar zijn verschillende meldingen,
//! dus getallen van vier of meer cijfers mogen niet tegenstrijdig zijn. Gemeten op twee maanden historie: ongeveer
//! 190 paren (0,1% van de meldingen).

/// Ruwe tekst met tekens die in schone P2000-berichten niet voorkomen: teken van ontvangstfouten.
pub fn verminkt(tekst: &str, beschadigd: bool) -> bool {
    beschadigd
        || tekst.chars().any(|c| {
            !(c.is_alphanumeric() || c.is_whitespace() || ".,:;()/'-+&!#%\"".contains(c))
        })
}

/// Getallen van vier of meer cijfers (ritnummers, capcodes, postcodes, huisnummers met toevoeging niet).
fn getallen(s: &str) -> Vec<&str> {
    s.split(|c: char| !c.is_ascii_digit()).filter(|g| g.len() >= 4).collect()
}

/// Tegenstrijdig als beide teksten getallen hebben en geen van beide sets een deel van de andere is.
fn tegenstrijdige_getallen(a: &str, b: &str) -> bool {
    let (ga, gb) = (getallen(a), getallen(b));
    if ga.is_empty() || gb.is_empty() {
        return false;
    }
    !(ga.iter().all(|g| gb.contains(g)) || gb.iter().all(|g| ga.contains(g)))
}

/// Gelijkenis 0..=1 op basis van de Levenshtein-afstand (per teken).
fn gelijkenis(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let max = a.len().max(b.len());
    if max == 0 {
        return 1.0;
    }
    let mut vorige: Vec<usize> = (0..=b.len()).collect();
    let mut rij = vec![0; b.len() + 1];
    for (i, ca) in a.iter().enumerate() {
        rij[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let kosten = usize::from(ca != cb);
            rij[j + 1] = (vorige[j] + kosten).min(vorige[j + 1] + 1).min(rij[j] + 1);
        }
        std::mem::swap(&mut vorige, &mut rij);
    }
    1.0 - vorige[b.len()] as f64 / max as f64
}

/// Zijn dit twee kopieën van hetzelfde bericht? (De aanroeper zorgt voor hetzelfde tijdvenster en een gedeelde
/// capcode.) Ja als de getallen niet tegenstrijdig zijn en óf één tekst een afgekapt stuk van de andere is (minstens
/// 12 tekens), óf één van beide verminkt is en ze voor minstens 80% gelijk zijn.
pub fn zelfde_bericht(a: &str, a_beschadigd: bool, b: &str, b_beschadigd: bool) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if a == b {
        return true;
    }
    if tegenstrijdige_getallen(a, b) {
        return false;
    }
    let (kort, lang) = if a.chars().count() <= b.chars().count() { (a, b) } else { (b, a) };
    if kort.chars().count() >= 12 && lang.contains(kort) {
        return true;
    }
    (verminkt(a, a_beschadigd) || verminkt(b, b_beschadigd)) && gelijkenis(a, b) >= 0.8
}

/// Zelfde frame, andere ontvanger: binnen [`NABIJ`] met een gedeelde capcode is het in FLEX vrijwel zeker dezelfde
/// uitzending. Is precies één kopie verminkt (bitfouten), dan horen ze bij elkaar, ook als een bitfout een ritnummer
/// tegenstrijdig maakte of de tekst zwaar beschadigd is. Twee schone teksten blijven via [`zelfde_bericht`] gaan:
/// twee echte berichten aan dezelfde capcode in hetzelfde frame komen voor.
pub fn zelfde_uitzending(a: &str, a_beschadigd: bool, b: &str, b_beschadigd: bool) -> bool {
    let (a, b) = (a.trim(), b.trim());
    zelfde_bericht(a, a_beschadigd, b, b_beschadigd)
        || (verminkt(a, a_beschadigd) != verminkt(b, b_beschadigd) && gelijkenis(a, b) >= 0.3)
}

/// Maximaal tijdverschil voor [`zelfde_uitzending`] (ontvangers lopen een paar seconden uit elkaar).
pub const NABIJ_SECONDEN: i64 = 8;

/// Is de nieuwe tekst beter dan de bestaande? Schoon gaat voor verminkt, daarna de langste (minder afgekapt).
pub fn nieuw_beter(bestaand: &str, bestaand_beschadigd: bool, nieuw: &str, nieuw_beschadigd: bool) -> bool {
    match (verminkt(bestaand, bestaand_beschadigd), verminkt(nieuw, nieuw_beschadigd)) {
        (true, false) => true,
        (false, true) => false,
        _ => nieuw.trim().chars().count() > bestaand.trim().chars().count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kopieen() {
        // Verminkt: één of meer tekens fout
        assert!(zelfde_bericht("P 1 123456 Letsel Kerkstraat Ergens", false, "P 1 123456 Let? Kerkstraat Ergens", false));
        assert!(zelfde_bericht("Aanrijding letsel?ationsweg Ergens", false, "Aanrijding letsel Stationsweg Ergens", false));
        // Afgekapt begin of eind
        assert!(zelfde_bericht("P 1 123456 Letsel Dorpsstraat Ergens-Dorp", false, "P 1 123456 Letsel Dorpsstraat Ergens", false));
        assert!(zelfde_bericht("ja) N217 Ergens ERGNS 196150", false, "A1 (DIA: ja) N217 Ergens ERGNS 196150", false));
        // Geen kopieën: opeenvolgende ritten, andere plek, te kort
        assert!(!zelfde_bericht("A1 Ergens rit: 206284 (Directe inzet: ja)", false, "A2 Ergens rit: 206285 (Directe inzet: ja)", false));
        assert!(!zelfde_bericht("B1 Ergens rit: 220232", true, "B2 Ergens rit: 220233", false));
        assert!(!zelfde_bericht("P 2 Stormschade Dorpsweg Ergens", false, "P 2 Stormschade Techno forum Nieuweweg Ergens", false));
        assert!(!zelfde_bericht("A1 Ergens", false, "A1 Ergens 118884", false));
        // Zonder verminking is alleen gelijkenis niet genoeg
        assert!(!zelfde_bericht("A1 Mulderstraat Ergens", false, "A1 Molenstraat Ergens", false));
    }

    #[test]
    fn zelfde_uitzending_herstelt_zware_verminking() {
        // bitfout in het ritnummer: los gezien tegenstrijdig, in hetzelfde frame dezelfde uitzending
        assert!(!zelfde_bericht("B1 Ergens rit: 220232", true, "B1 Ergens rit: 220233", false));
        assert!(zelfde_uitzending("B1 Ergens rit: 220232", true, "B1 Ergens rit: 220233", false));
        assert!(zelfde_uitzending("A2 ?r#e^s Kerk?r 12", true, "A2 Ergens Kerkstraat 12345", false));
        // twee schone, verschillende berichten blijven apart; onzin zonder overeenkomst ook
        assert!(!zelfde_uitzending("A1 Ergens rit: 206284", false, "A2 Ergens rit: 206285", false));
        assert!(!zelfde_uitzending("??##^^", true, "P 1 Brand woning Dorpsstraat Ergens", false));
    }

    #[test]
    fn beste_tekst() {
        assert!(nieuw_beter("P 1 Let? Kerkstraat", false, "P 1 Letsel Kerkstraat", false));
        assert!(!nieuw_beter("P 1 Letsel Kerkstraat", false, "P 1 Letsel Kerkstraat", true));
        assert!(nieuw_beter("P 1 Letsel Kerkstraat", false, "P 1 Letsel Kerkstraat Ergens", false));
        assert!(!nieuw_beter("P 1 Letsel Kerkstraat Ergens", false, "P 1 Letsel Kerkstraat", false));
    }

    #[test]
    fn hulpjes() {
        assert!(verminkt("Let^?raat", false) && !verminkt("P 2 (Kleine BR) Stank/hind. lucht: 'x' & y", false));
        assert!(tegenstrijdige_getallen("rit 206284", "rit 206285") && !tegenstrijdige_getallen("rit 206284", "x 206284 y"));
        assert!((gelijkenis("abcd", "abcd") - 1.0).abs() < 1e-9 && gelijkenis("abcd", "abxd") > 0.7);
    }
}
