//! Capcodes → eenheid (discipline, regio, plaats, omschrijving), uit capcode.nl (`scripts/capcodes.py` →
//! `capcodes.json`, ingebakken). Gebruikt bij het opslaan van een melding en bij het aanvullen van oudere meldingen.

use std::collections::HashMap;
use std::sync::OnceLock;

use p2000_model::api::{Eenheid, Post};

fn tabel() -> &'static HashMap<u32, Eenheid> {
    static T: OnceLock<HashMap<u32, Eenheid>> = OnceLock::new();
    T.get_or_init(|| {
        let ruw: HashMap<String, [String; 4]> = serde_json::from_str(include_str!("capcodes.json")).unwrap_or_default();
        // Posten: {capcode: [lat, lon, plaats]} (scripts/posten.py)
        let posten: HashMap<String, (f64, f64, String)> = serde_json::from_str(include_str!("posten.json")).unwrap_or_default();
        ruw.into_iter()
            .filter_map(|(c, [discipline, regio, plaats, omschrijving])| {
                let capcode = c.parse().ok()?;
                let post = posten.get(&c).map(|(lat, lon, p)| Post { plaats: p.clone(), lat: *lat, lon: *lon });
                Some((capcode, Eenheid { capcode, discipline, regio, plaats, omschrijving, post }))
            })
            .collect()
    })
}

/// Bekende eenheden bij deze capcodes (onbekende worden overgeslagen), in dezelfde volgorde.
pub fn eenheden(capcodes: &[u32]) -> Vec<Eenheid> {
    capcodes.iter().filter_map(|c| tabel().get(c).cloned()).collect()
}

/// Regionummer volgens de capcodes: de meest voorkomende regio onder de eenheden (gelijk: de eerste).
pub fn regio(eenheden: &[Eenheid]) -> Option<u8> {
    let mut tel: Vec<(u8, usize)> = Vec::new();
    for r in eenheden.iter().filter_map(|e| p2000_model::regio::uit_naam(&e.regio)) {
        match tel.iter_mut().find(|t| t.0 == r) {
            Some(t) => t.1 += 1,
            None => tel.push((r, 1)),
        }
    }
    tel.iter().max_by_key(|t| t.1).map(|t| t.0)
}

/// Discipline volgens de capcodes, in de namen van `p2000_model::classify` (ambulance/brandweer/politie/knrm).
pub fn discipline(eenheden: &[Eenheid]) -> Option<&'static str> {
    eenheden.iter().find_map(|e| match e.discipline.as_str() {
        "Ambulance" => Some("ambulance"),
        "Brandweer" => Some("brandweer"),
        "Politie" => Some("politie"),
        "KNRM" | "Reddingsbrigade" => Some("knrm"),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabel_en_regios() {
        assert!(tabel().len() > 15_000, "{}", tabel().len());
        let e = eenheden(&[302231, 1, 120999]);
        assert_eq!(e.iter().map(|e| e.capcode).collect::<Vec<_>>(), [302231, 120999]);
        assert_eq!(e[0].regio, "Friesland");
        assert_eq!(regio(&e[..1]), Some(2));
        assert_eq!(eenheden(&[303102])[0].post.as_ref().map(|p| p.plaats.as_str()), Some("Buitenpost"));
        assert_eq!(discipline(&e), Some("ambulance"));
        // Elke regionaam in de gegevens moet herkend worden (behalve wat geen veiligheidsregio is)
        let mut onbekend: Vec<&str> = tabel()
            .values()
            .map(|e| e.regio.as_str())
            .filter(|r| p2000_model::regio::uit_naam(r).is_none() && !matches!(*r, "Landelijk" | "Onbekend" | "Renswoude" | ""))
            .collect();
        onbekend.sort();
        onbekend.dedup();
        assert!(onbekend.is_empty(), "niet herkend: {onbekend:?}");
    }
}
