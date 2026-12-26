//! Locaties bij meldingen: PDOK Locatieserver (geocoder van de overheid, CORS open, geen sleutel)
//! en de PDOK BRT-achtergrondkaart als tegelbron voor `walkers`.

use std::collections::HashMap;
use std::sync::mpsc::Sender;

use p2000_model::api::Melding;
use walkers::sources::{Attribution, TileSource};
use walkers::{lon_lat, Position, TileId};

/// Zoekterm voor de geocoder: het adres uit de tekst (straat en/of postcode, met plaats), anders niets.
/// Alleen een plaatsnaam is te grof en vaak een afkorting (SPIJKN), dus die slaan we over.
pub fn zoekterm(m: &Melding) -> Option<String> {
    p2000_model::api::adres(&m.tekst).map(|a| a.zoekterm())
}

/// Zoekterm alleen voor meldingen waar de server (nog) geen locatie voor heeft.
pub fn nog_zoeken(m: &Melding) -> Option<String> {
    m.locatie.is_none().then(|| zoekterm(m)).flatten()
}

/// Positie van een melding: de locatie van de server, anders wat de browser zelf bij PDOK vond.
pub fn positie(m: &Melding, geo: &Geocoder) -> Option<Position> {
    match &m.locatie {
        Some(l) => Some(lon_lat(l.lon, l.lat)),
        None => geo.positie(&zoekterm(m)?),
    }
}

/// Heeft de melding iets om op de kaart te zetten (locatie of adres)?
pub fn plaatsbaar(m: &Melding) -> bool {
    m.locatie.is_some() || zoekterm(m).is_some()
}

pub enum Uitkomst {
    /// Positie en de naam die PDOK erbij geeft (bijv. `Kleiweg, Rotterdam`).
    Gevonden(Position, String),
    Onbekend,
}

/// Cache van zoekterm -> positie; `None` = opgevraagd, nog geen antwoord.
#[derive(Default)]
pub struct Geocoder {
    cache: HashMap<String, Option<Uitkomst>>,
    bezig: usize,
}

const MAX_GELIJKTIJDIG: usize = 4;

impl Geocoder {
    pub fn positie(&self, term: &str) -> Option<Position> {
        match self.cache.get(term) {
            Some(Some(Uitkomst::Gevonden(p, _))) => Some(*p),
            _ => None,
        }
    }

    /// Wat PDOK bij de term vond (`Some(None)`: niets gevonden; `None`: nog niet bekend).
    pub fn naam(&self, term: &str) -> Option<Option<&str>> {
        match self.cache.get(term)? {
            Some(Uitkomst::Gevonden(_, n)) => Some(Some(n)),
            Some(Uitkomst::Onbekend) => Some(None),
            None => None,
        }
    }

    pub fn antwoord(&mut self, term: String, u: Uitkomst) {
        self.bezig = self.bezig.saturating_sub(1);
        self.cache.insert(term, Some(u));
    }

    /// Vraagt onbekende termen op (maximaal een paar tegelijk); antwoorden komen via `tx`.
    pub fn vraag<'a>(
        &mut self,
        termen: impl Iterator<Item = String> + 'a,
        tx: &Sender<super::app::Inbox>,
        ctx: &egui::Context,
    ) {
        for term in termen {
            if self.bezig >= MAX_GELIJKTIJDIG {
                return;
            }
            if self.cache.contains_key(&term) {
                continue;
            }
            self.cache.insert(term.clone(), None);
            self.bezig += 1;
            let url = format!(
                "https://api.pdok.nl/bzk/locatieserver/search/v3_1/free?rows=1&fl=centroide_ll,weergavenaam\
                 &fq=type:(adres%20OR%20weg%20OR%20postcode)&q={}",
                urlencode(&term)
            );
            let (tx, ctx) = (tx.clone(), ctx.clone());
            ehttp::fetch(ehttp::Request::get(url), move |r| {
                let u = r
                    .ok()
                    .and_then(|r| r.json::<serde_json::Value>().ok())
                    .and_then(|v| {
                        let doc = &v["response"]["docs"][0];
                        let p = doc["centroide_ll"].as_str().and_then(punt)?;
                        Some(Uitkomst::Gevonden(p, doc["weergavenaam"].as_str().unwrap_or_default().to_string()))
                    })
                    .unwrap_or(Uitkomst::Onbekend);
                let _ = tx.send(super::app::Inbox::Geo(term, u));
                ctx.request_repaint();
            });
        }
    }
}

/// `POINT(4.31289663 51.85850249)` -> positie.
fn punt(s: &str) -> Option<Position> {
    let inner = s.strip_prefix("POINT(")?.strip_suffix(')')?;
    let (lon, lat) = inner.split_once(' ')?;
    Some(lon_lat(lon.parse().ok()?, lat.parse().ok()?))
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// PDOK BRT-achtergrondkaart (WMTS, Web Mercator), variant `standaard` of `grijs`.
pub struct Brt(pub &'static str);

impl TileSource for Brt {
    fn tile_url(&self, t: TileId) -> String {
        format!(
            "https://service.pdok.nl/brt/achtergrondkaart/wmts/v2_0/{}/EPSG:3857/{}/{}/{}.png",
            self.0, t.zoom, t.x, t.y
        )
    }

    fn attribution(&self) -> Attribution {
        Attribution {
            text: "Kadaster / PDOK (BRT-Achtergrondkaart)",
            url: "https://www.pdok.nl/introductie/-/article/basisregistratie-topografie-achtergrondkaarten-brt-a-",
            logo_light: None,
            logo_dark: None,
        }
    }

    fn max_zoom(&self) -> u8 {
        19
    }
}

/// PDOK Luchtfoto (WMTS, Actueel_orthoHR, tot ~8 cm/px, CORS open, geen sleutel).
pub struct Luchtfoto;

impl TileSource for Luchtfoto {
    fn tile_url(&self, t: TileId) -> String {
        format!(
            "https://service.pdok.nl/hwh/luchtfotorgb/wmts/v1_0/Actueel_orthoHR/EPSG:3857/{}/{}/{}.jpeg",
            t.zoom, t.x, t.y
        )
    }

    fn attribution(&self) -> Attribution {
        Attribution {
            text: "Beeldmateriaal Nederland / PDOK (Luchtfoto HR)",
            url: "https://www.pdok.nl/introductie/-/article/pdok-luchtfoto-rgb-open-",
            logo_light: None,
            logo_dark: None,
        }
    }

    fn max_zoom(&self) -> u8 {
        20
    }
}

/// RainViewer neerslagradar als transparante overlay-laag. `host` + `pad` komen uit weather-maps.json.
pub struct Radar {
    pub host: String,
    pub pad: String,
}

impl TileSource for Radar {
    fn tile_url(&self, t: TileId) -> String {
        // {host}{pad}/{size}/{z}/{x}/{y}/{kleurenschema}/{opties}.png — 2 = universeel schema, 1_1 = glad+met randen.
        format!("{}{}/256/{}/{}/{}/2/1_1.png", self.host, self.pad, t.zoom, t.x, t.y)
    }

    fn attribution(&self) -> Attribution {
        Attribution {
            text: "Neerslag: RainViewer",
            url: "https://www.rainviewer.com/",
            logo_light: None,
            logo_dark: None,
        }
    }

    fn max_zoom(&self) -> u8 {
        12
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdok_punt() {
        let p = punt("POINT(4.31289663 51.85850249)").unwrap();
        assert!((p.x() - 4.31289663).abs() < 1e-9 && (p.y() - 51.85850249).abs() < 1e-9);
        assert_eq!(urlencode("3202EZ Spijkenisse"), "3202EZ%20Spijkenisse");
    }
}
