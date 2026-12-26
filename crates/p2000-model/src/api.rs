//! Typen tussen `p2000-web` (actix + SurrealDB) en de egui-frontend (`p2000-ui`).
//!
//! REST:
//!   GET /api/meldingen?limit=&voor=&na=&zoek=&discipline=&prio=&capcode=&regio=&test=
//!                                                                       -> `Vec<Melding>` (nieuwste eerst);
//!                                                                          `regio=2,11` (nummers), `test=false` verbergt testoproepen,
//!                                                                          `incident=woningbrand,reanimatie`
//!   GET /api/bundel/<id>                                                -> `Vec<Melding>` van één incident (oudste eerst)
//!   GET /api/melding/<id>                                               -> `Option<Melding>` (ook deelpagina /melding/<id>)
//!   GET /api/lopend?minuten=30                                          -> `Vec<Inzet>` (lopende incidenten, nieuwste eerst)
//!   GET /api/nodes                                                      -> `Vec<NodeStatus>`
//!   GET /api/helikopters                                                -> `Vec<Heli>` (ADS-B, adsb.lol)
//!   GET /api/stats?uren=24                                              -> `Stats`
//!   POST /api/query  (body: SurrealQL, alleen-lezen gebruiker)           -> `Vec<QueryUitkomst>`, één per statement
//! WebSocket:
//!   GET /api/live                                                       -> stroom van `LiveEvent` (JSON-tekstframes)
//!   GET /api/tabel?waar=<SurrealQL-voorwaarde>                          -> `Rijen`, daarna `Melding`-events van een
//!                                                                          eigen `LIVE SELECT` (of `Fout`)

use serde::{Deserialize, Serialize};

use crate::Prio;

/// Een melding zoals opgeslagen in SurrealDB (tabel `melding`). Hetzelfde bericht dat binnen
/// korte tijd via meerdere nodes binnenkomt, wordt samengevoegd tot één melding (`nodes`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Melding {
    /// Record-sleutel in SurrealDB (zonder `melding:`).
    pub id: String,
    /// Eerste ontvangst (RFC 3339, UTC).
    pub tijd: String,
    pub tekst: String,
    pub capcodes: Vec<u32>,
    pub discipline: String,
    pub prio: Prio,
    /// `alpha`, `numeric`, ...
    #[serde(default)]
    pub soort: String,
    /// Nodes die het bericht ontvingen.
    #[serde(default)]
    pub nodes: Vec<String>,
    /// Beste RSSI over alle nodes (dBm).
    #[serde(default)]
    pub rssi: Option<f32>,
    #[serde(default)]
    pub postcode: Option<String>,
    #[serde(default)]
    pub plaats: Option<String>,
    /// Bitfouten volgens de decoder.
    #[serde(default)]
    pub beschadigd: bool,
    /// Veiligheidsregio 1-25 (heuristiek, [`crate::regio`]).
    #[serde(default)]
    pub regio: Option<u8>,
    /// Test-/proefoproep ([`crate::is_test`]).
    #[serde(default)]
    pub test: bool,
    /// Wat bekend is over de capcodes (capcode.nl), in dezelfde volgorde; onbekende capcodes ontbreken.
    #[serde(default)]
    pub eenheden: Vec<Eenheid>,
    /// Waar het is (PDOK, door de server opgezocht); ontbreekt als er niets bruikbaars in de tekst staat.
    #[serde(default)]
    pub locatie: Option<Locatie>,
    /// Soort incident ([`crate::incident::soort`], code zoals `woningbrand`). Niet te verwarren met `soort`
    /// (het FLEX-berichttype).
    #[serde(default)]
    pub incident: Option<String>,
    /// Ziekenhuis waar de rit heen gaat ([`crate::incident::ziekenhuis`]).
    #[serde(default)]
    pub ziekenhuis: Option<String>,
    /// Incident waar deze melding bij hoort (meldingen dicht bij elkaar in plaats en tijd); `/api/bundel/<id>`.
    #[serde(default)]
    pub bundel: Option<String>,
    /// Aantal meldingen in die bundel.
    #[serde(default)]
    pub bundel_n: Option<u32>,
    /// Weer op de plek bij binnenkomst (Open-Meteo), alleen voor meldingen die live binnenkwamen.
    #[serde(default)]
    pub weer: Option<Weer>,
}

/// Weer op een plek en tijd (Open-Meteo, "current"; KNMI-modellen voor Nederland).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Weer {
    pub temp: f32,
    pub neerslag_mm: f32,
    pub wind_kmh: f32,
    pub windstoten_kmh: f32,
    pub windrichting: f32,
    /// WMO-weercode.
    pub code: u8,
}

impl Weer {
    /// WMO-code in het Nederlands.
    pub fn omschrijving(&self) -> &'static str {
        match self.code {
            0 => "onbewolkt",
            1 => "vrijwel onbewolkt",
            2 => "half bewolkt",
            3 => "bewolkt",
            45 | 48 => "mist",
            51..=57 => "motregen",
            61 | 80 => "lichte regen",
            63 | 81 => "regen",
            65 | 82 => "zware regen",
            66 | 67 => "ijzel",
            71..=77 | 85 | 86 => "sneeuw",
            95..=99 => "onweer",
            _ => "onbekend",
        }
    }

    /// Windrichting als N, NO, O, ... (waar de wind vandaan komt).
    pub fn windrichting_nl(&self) -> &'static str {
        const R: [&str; 8] = ["N", "NO", "O", "ZO", "Z", "ZW", "W", "NW"];
        R[(((self.windrichting % 360.0) + 22.5) / 45.0) as usize % 8]
    }

    /// Kort voor in de lijst: `8° bewolkt · wind 14 km/u NO`.
    pub fn kort(&self) -> String {
        let mut t = format!("{:.0}° {} · wind {:.0} km/u {}", self.temp, self.omschrijving(), self.wind_kmh, self.windrichting_nl());
        if self.neerslag_mm > 0.0 {
            t += &format!(" · {:.1} mm", self.neerslag_mm);
        }
        t
    }
}

/// Plek van een melding volgens de PDOK Locatieserver.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Locatie {
    pub lat: f64,
    pub lon: f64,
    /// `adres`, `postcode`, `weg` (straat) of `woonplaats` (alleen de plaats: grof).
    pub precisie: String,
    /// Wat PDOK vond, bijv. `Kleiweg, 3045PM Rotterdam`.
    #[serde(default)]
    pub naam: String,
    #[serde(default)]
    pub woonplaats: String,
    #[serde(default)]
    pub gemeente: String,
    #[serde(default)]
    pub provincie: String,
}

impl Locatie {
    /// Precies genoeg voor de kaart en de regio (niet alleen een woonplaats)?
    pub fn precies(&self) -> bool {
        self.precisie != "woonplaats"
    }
}

/// Een capcode met wat capcode.nl erover weet: bijv. `0302231` Ambulance, Friesland, Leeuwarden, "Polkewiersbrug".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Eenheid {
    pub capcode: u32,
    /// Ambulance, Brandweer, Politie, KNRM, Reddingsbrigade, ...
    #[serde(default)]
    pub discipline: String,
    /// Regionaam zoals capcode.nl hem schrijft.
    #[serde(default)]
    pub regio: String,
    #[serde(default)]
    pub plaats: String,
    #[serde(default)]
    pub omschrijving: String,
    /// Plaats van de post/kazerne (centrum van de woonplaats; `scripts/posten.py`), als die bekend is.
    /// Weglaten als leeg: SurrealDB wil bij `option` NONE, geen NULL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post: Option<Post>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Post {
    pub plaats: String,
    pub lat: f64,
    pub lon: f64,
}

impl Eenheid {
    /// Kort voor in de lijst: `0302231 Leeuwarden- Polkewiersbrug` (plaats alleen als die niet al in de omschrijving staat).
    pub fn kort(&self) -> String {
        let mut t = format!("{:07}", self.capcode);
        if !self.plaats.is_empty() && !self.omschrijving.contains(&self.plaats) {
            t += &format!(" {}", self.plaats);
        }
        if !self.omschrijving.is_empty() {
            t += &format!(" {}", self.omschrijving);
        }
        t
    }
}

/// Laatste status van een P2000-node (`p2000/<node>/status`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeStatus {
    pub node: String,
    #[serde(default)]
    pub serial_connected: bool,
    #[serde(default)]
    pub messages_total: u64,
    #[serde(default)]
    pub zenoh_peers: u64,
    /// RFC 3339 volgens de node.
    #[serde(default)]
    pub updated_at: String,
    /// Accuspanning decoder (V).
    #[serde(default)]
    pub vbat: Option<f32>,
    /// RSSI laatste FLEX-sync (dBm).
    #[serde(default)]
    pub rssi: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Actie {
    Nieuw,
    Bijgewerkt,
    Verwijderd,
}

/// Bericht over de WebSocket `/api/live`. Gevoed door SurrealDB live queries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
// API van p2000-model stabiel houden (ook gebruikt door p2000-ui en ledblok).
#[allow(clippy::large_enum_variant)]
pub enum LiveEvent {
    Hallo { versie: String },
    Melding { actie: Actie, melding: Melding },
    Node { status: NodeStatus },
    /// Beginstand van `/api/tabel` (nieuwste eerst).
    Rijen { meldingen: Vec<Melding> },
    /// Fout in de query van `/api/tabel`; de verbinding wordt daarna gesloten.
    Fout { melding: String },
    /// Helikopters boven Nederland (ADS-B, elke ~20 s; ook `/api/helikopters`).
    Helikopters { lijst: Vec<Heli> },
}

/// Helikopter volgens ADS-B (adsb.lol, ODbL): Lifeliners, politie, kustwacht, Duitse traumaheli's, ...
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Heli {
    pub hex: String,
    #[serde(default)]
    pub callsign: String,
    #[serde(default)]
    pub registratie: String,
    /// ICAO-type, bijv. EC45 (H145), EC35 (H135), A139.
    #[serde(default)]
    pub soort: String,
    pub lat: f64,
    pub lon: f64,
    /// Hoogte in voet (barometrisch); `None` = op de grond.
    #[serde(default)]
    pub hoogte_ft: Option<f32>,
    #[serde(default)]
    pub koers: Option<f32>,
    /// Snelheid over de grond in knopen.
    #[serde(default)]
    pub snelheid_kn: Option<f32>,
}

impl Heli {
    /// Naam om te tonen: callsign, anders registratie, anders hex.
    pub fn naam(&self) -> &str {
        [&self.callsign, &self.registratie, &self.hex].into_iter().find(|s| !s.is_empty()).map_or("?", |s| s.as_str())
    }
}

/// Een lopend incident (`/api/lopend`): meldingen van hetzelfde incident met recente activiteit.
/// De server stelt het samen uit de bundel; de nieuwste melding (`laatste`) draagt plaats, kaart en tekst.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Inzet {
    /// Bundel-id, of het melding-id als de melding (nog) niet gebundeld is.
    pub id: String,
    /// Meest recente melding van het incident.
    pub laatste: Melding,
    /// Aantal meldingen in dit incident binnen het venster.
    pub meldingen_n: u32,
    /// Aantal verschillende capcodes (ingezette eenheden) over alle meldingen.
    pub capcodes_n: u32,
    /// Betrokken disciplines (Brandweer, Ambulance, …), gesorteerd.
    pub disciplines: Vec<String>,
    /// Vroegste tijd van het incident (RFC 3339, UTC).
    pub begin: String,
    /// Opschaling/grote inzet: veel eenheden of meerdere disciplines tegelijk.
    pub groot: bool,
}

/// Resultaat van één statement uit `/api/query`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QueryUitkomst {
    Ok(serde_json::Value),
    Fout(String),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Telling {
    pub sleutel: String,
    pub aantal: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Stats {
    pub uren: u32,
    pub totaal: u64,
    pub per_discipline: Vec<Telling>,
    pub per_prio: Vec<Telling>,
    /// Per uur, sleutel = `YYYY-MM-DDTHH` (UTC), oplopend.
    pub per_uur: Vec<Telling>,
    /// Per veiligheidsregio, sleutel = nummer (`"2"`), meeste eerst; zonder testoproepen en onbekende regio.
    #[serde(default)]
    pub per_regio: Vec<Telling>,
    /// Per soort incident (code), meeste eerst; zonder testoproepen en onbekende soort.
    #[serde(default)]
    pub per_incident: Vec<Telling>,
    /// Heatmap dag×uur (UTC), 168 waarden: index = weekdag(0=ma … 6=zo) × 24 + uur. Leeg = niet berekend.
    #[serde(default)]
    pub per_dag_uur: Vec<u32>,
}

/// Haalt een Nederlandse postcode (`1234AB` of `1234 AB`) en het woord daarna (meestal de plaats) uit
/// een P2000-tekst, bijv. `A2 AMBU 17110 Piet Mondriaanpad 3202EZ Spijkenisse SPIJKN bon 167467`.
pub fn postcode_plaats(tekst: &str) -> Option<(String, Option<String>)> {
    let w: Vec<&str> = tekst.split_whitespace().collect();
    let digits = |s: &str| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) && !s.starts_with('0');
    let letters = |s: &str| s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase());
    let plaats = |i: usize| {
        w.get(i)
            .filter(|p| p.chars().next().is_some_and(char::is_alphabetic))
            .filter(|p| p.chars().any(char::is_lowercase))
            .map(|p| p.trim_end_matches(',').to_string())
    };
    for i in 0..w.len() {
        let t = w[i];
        if t.len() == 6 && digits(&t[..4]) && letters(&t[4..]) {
            return Some((t.to_string(), plaats(i + 1)));
        }
        if digits(t) && w.get(i + 1).is_some_and(|n| letters(n)) {
            return Some((format!("{t}{}", w[i + 1]), plaats(i + 2)));
        }
    }
    None
}

/// Hectometerpaal uit een P2000-tekst: weg (`A12`, `N304`) en hectometernummer (km × 10), bijv.
/// `Prio 3 A12 Li 7,8 SGRAVH` → (`A12`, 78), `N304 - Apeldoornseweg 16,4 Hoenderloo` → (`N304`, 164).
pub fn hectometer(tekst: &str) -> Option<(String, u32)> {
    let w: Vec<&str> = tekst.split_whitespace().collect();
    let weg = |t: &str| {
        let t = t.trim_matches(|c: char| !c.is_alphanumeric());
        (t.len() >= 2 && t.len() <= 4 && (t.starts_with('A') || t.starts_with('N')) && t[1..].bytes().all(|b| b.is_ascii_digit()))
            .then(|| t.to_string())
    };
    let km = |t: &str| {
        let t = t.trim_end_matches(|c: char| !c.is_ascii_digit());
        let (a, b) = t.split_once([',', '.'])?;
        if a.is_empty() || a.len() > 3 || b.len() != 1 || !a.bytes().chain(b.bytes()).all(|x| x.is_ascii_digit()) {
            return None;
        }
        Some(a.parse::<u32>().ok()? * 10 + b.parse::<u32>().ok()?)
    };
    w.iter().enumerate().find_map(|(i, t)| {
        // A0/A1/A2 vooraan is de ambulanceprioriteit, geen snelweg
        if i == 0 && matches!(*t, "A0" | "A1" | "A2") {
            return None;
        }
        let weg = weg(t)?;
        w[i + 1..w.len().min(i + 7)].iter().find_map(|x| km(x)).map(|hm| (weg, hm))
    })
}

/// Adres uit een P2000-tekst (heuristiek): straat, postcode (`1234AB` of alleen `1234`) en plaats.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Adres {
    pub straat: Option<String>,
    pub postcode: Option<String>,
    pub plaats: Option<String>,
}

impl Adres {
    /// Leesbaar, bijv. `Kleiweg, 3045PM Rotterdam`.
    pub fn tekst(&self) -> String {
        let rest: Vec<&str> = [&self.postcode, &self.plaats].into_iter().flatten().map(String::as_str).collect();
        match (&self.straat, rest.is_empty()) {
            (Some(s), true) => s.clone(),
            (Some(s), false) => format!("{s}, {}", rest.join(" ")),
            (None, _) => rest.join(" "),
        }
    }

    /// Zoekterm voor een geocoder (PDOK Locatieserver).
    pub fn zoekterm(&self) -> String {
        [&self.straat, &self.postcode, &self.plaats].into_iter().flatten().cloned().collect::<Vec<_>>().join(" ")
    }
}

/// Achtervoegsels van straatnamen (`Mozartstraat`, `Plaszoom`). Bewust zonder `dam`, `haven` en `veld`:
/// daarop eindigen ook veel plaatsnamen (Rotterdam, Barneveld).
const STRAAT: [&str; 21] = [
    "straat", "weg", "laan", "plein", "dijk", "singel", "kade", "gracht", "pad", "dreef", "hof", "steeg", "park",
    "baan", "ring", "markt", "wal", "erf", "zoom", "brug", "plantsoen",
];
const TUSSENVOEGSELS: [&str; 13] = ["van", "der", "den", "de", "het", "'t", "in", "aan", "op", "ter", "ten", "en", "bij"];

fn kaal(w: &str) -> &str {
    w.trim_matches(|c: char| matches!(c, ',' | ';' | ':'))
}

fn is_tussenvoegsel(w: &str) -> bool {
    TUSSENVOEGSELS.iter().any(|t| t.eq_ignore_ascii_case(w))
}

/// Bijvoeglijk woord voor een straatnaam: `Lange` Dreef, `Zevenkampse` Ring, `Kromme`.
fn is_bijvoeglijk(w: &str) -> bool {
    w.len() >= 4 && w.starts_with(|c: char| c.is_uppercase()) && w.ends_with('e')
}

fn is_straat(w: &str, vorige: Option<&str>) -> bool {
    let l = kaal(w).to_lowercase();
    if !w.starts_with(|c: char| c.is_alphabetic()) || l.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    STRAAT.iter().any(|s| {
        (l.len() > s.len() + 1 && l.ends_with(s)) || (l == *s && vorige.is_some_and(is_bijvoeglijk))
    })
}

/// Afkorting van een plaats in de stijl van de meldkamer (6 hoofdletters, weinig klinkers: `SGRAVH`, `ROTTDM`).
fn is_plaatscode(w: &str) -> bool {
    let klinkers = w.chars().filter(|c| "AEIOUY".contains(*c)).count();
    w.len() == 6 && w.chars().all(|c| c.is_ascii_uppercase()) && klinkers <= 2
}

fn titel(w: &str) -> String {
    if w.len() > 1 && w.chars().all(|c| !c.is_lowercase()) {
        let mut c = w.chars();
        let eerste = c.next().unwrap_or_default();
        eerste.to_string() + &c.as_str().to_lowercase()
    } else {
        w.to_string()
    }
}

/// Zoekt een adres in een P2000-tekst: eerst een straatnaam (met postcode en plaats erna), anders
/// alleen postcode + plaats. `None` als er niets bruikbaars in staat.
pub fn adres(tekst: &str) -> Option<Adres> {
    let w: Vec<&str> = tekst.split_whitespace().collect();
    let Some(i) = (0..w.len()).find(|&i| is_straat(w[i], i.checked_sub(1).map(|j| w[j]))) else {
        return postcode_plaats(tekst).map(|(pc, pl)| Adres { straat: None, postcode: Some(pc), plaats: pl });
    };

    // Terug: bijvoeglijke woorden, voorletters en tussenvoegsels (met het woord ervoor)
    let mut begin = i;
    let mut na_tussenvoegsel = false;
    while begin > 0 {
        let v = w[begin - 1];
        if is_tussenvoegsel(v) {
            na_tussenvoegsel = true;
        } else if is_bijvoeglijk(v) || (v.ends_with('.') && v.starts_with(|c: char| c.is_uppercase())) {
            na_tussenvoegsel = false;
        } else if na_tussenvoegsel && v.starts_with(|c: char| c.is_uppercase()) && !is_plaatscode(v) {
            begin -= 1;
            break;
        } else {
            break;
        }
        begin -= 1;
    }
    while begin < i && is_tussenvoegsel(w[begin]) {
        begin += 1;
    }
    let straat = w[begin..=i].iter().map(|s| kaal(s)).collect::<Vec<_>>().join(" ");

    // Vooruit: postcode, dan plaats
    let mut j = i + 1;
    let mut postcode = None;
    if let Some(n) = w.get(j).map(|s| kaal(s)) {
        let cijfers = |s: &str| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()) && !s.starts_with('0');
        if n.len() == 6 && cijfers(&n[..4]) && n[4..].bytes().all(|b| b.is_ascii_uppercase()) {
            postcode = Some(n.to_string());
            j += 1;
        } else if cijfers(n) {
            postcode = Some(match w.get(j + 1) {
                Some(l) if l.len() == 2 && l.bytes().all(|b| b.is_ascii_uppercase()) => {
                    j += 1;
                    format!("{n}{l}")
                }
                _ => n.to_string(),
            });
            j += 1;
        }
    }
    let mut plaats: Vec<String> = Vec::new();
    while let Some(&p) = w.get(j) {
        let k = kaal(p);
        let hoofdletters = k.len() > 1 && k.chars().all(|c| !c.is_lowercase());
        if k.is_empty() || k != p && p.ends_with(':') || k.chars().any(|c| c.is_ascii_digit()) || k.starts_with('(')
            || is_plaatscode(k) || matches!(k, "Rit" | "rit" | "bon" | "VWS" | "Ongeval" | "Prio")
            || plaats.len() >= 4
        {
            break;
        }
        // Kruising (`Oude Haagweg Burgemeester Hovylaan`): wat ervoor stond was geen plaats
        if is_straat(k, plaats.last().map(String::as_str)) {
            plaats.clear();
            break;
        }
        if is_tussenvoegsel(k) && !plaats.is_empty() || k.starts_with('\'') || k.starts_with(|c: char| c.is_uppercase()) {
            plaats.push(titel(k));
            if hoofdletters {
                break;
            }
        } else {
            break;
        }
        j += 1;
    }
    while plaats.last().is_some_and(|p| is_tussenvoegsel(p)) {
        plaats.pop();
    }
    let plaats = (!plaats.is_empty()).then(|| plaats.join(" "));
    Some(Adres { straat: Some(straat), postcode, plaats })
}

/// Diep-link uit een URL-hash (met of zonder `#`, hoofdlettergevoelig): `(incident?, id)`;
/// voor `melding=<id>` is incident None. Andere segmenten (`regio=…`, tabs) tellen niet.
pub fn diep_link(hash: &str) -> Option<(Option<String>, String)> {
    hash.trim_start_matches('#').split(',').find_map(|seg| {
        let seg = seg.trim();
        if let Some(v) = seg.strip_prefix("melding=") {
            (!v.is_empty()).then(|| (None, v.to_string()))
        } else if let Some(v) = seg.strip_prefix("incident=") {
            (!v.is_empty()).then(|| (Some(v.to_string()), v.to_string()))
        } else {
            None
        }
    })
}

/// Voegt `extra` toe aan `lijst` (nieuwste eerst) op tijdvolgorde, zonder dubbele id's. Voor diep-links
/// (#melding=/#incident=): die meldingen moeten na het (her)laden van de lijst blijven staan.
pub fn voeg_in(lijst: &mut Vec<Melding>, extra: &[Melding]) {
    for m in extra.iter().rev() {
        if !lijst.iter().any(|x| x.id == m.id) {
            let pos = lijst.partition_point(|x| x.tijd > m.tijd);
            lijst.insert(pos, m.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{diep_link, voeg_in};

    #[test]
    fn diep_link_uit_hash() {
        assert_eq!(diep_link("#melding=g5zthutyxjizf0x2pdk9"), Some((None, "g5zthutyxjizf0x2pdk9".into())));
        // hoofdlettergevoelig (record-id's), andere segmenten (regio, tab) negeren
        assert_eq!(diep_link("regio=13, incident=AbC"), Some((Some("AbC".into()), "AbC".into())));
        assert_eq!(diep_link("#kaart"), None);
        assert_eq!(diep_link("#melding="), None);
        assert_eq!(diep_link(""), None);
    }

    fn m(id: &str, tijd: &str) -> Melding {
        serde_json::from_value(serde_json::json!({
            "id": id, "tijd": tijd, "tekst": "", "capcodes": [], "discipline": "", "prio": "unknown"
        })).unwrap()
    }

    #[test]
    fn diep_link_blijft_na_herladen() {
        // Lijst (nieuwste eerst) wordt vervangen; een oudere diep-link-melding moet op tijdvolgorde terugkomen
        let mut lijst = vec![m("c", "2026-12-15T10:00:00Z"), m("a", "2026-12-01T10:00:00Z")];
        let vast = vec![m("b", "2026-12-08T21:39:13Z")];
        voeg_in(&mut lijst, &vast);
        assert_eq!(lijst.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["c", "b", "a"]);
        // Al aanwezig: niet dubbel
        voeg_in(&mut lijst, &vast);
        assert_eq!(lijst.len(), 3);
    }

    use super::*;

    fn a(t: &str) -> Option<String> {
        adres(t).map(|a| a.tekst())
    }

    #[test]
    fn adressen() {
        assert_eq!(a("A1 13162 Crynssenstraat 1058 Amsterdam 105893").as_deref(), Some("Crynssenstraat, 1058 Amsterdam"));
        assert_eq!(a("B2 AMBU 17211 Kleiweg 3045PM Rotterdam ROTTDM bon 168931").as_deref(), Some("Kleiweg, 3045PM Rotterdam"));
        assert_eq!(a("A1 13164 Wethouder In 't Veldstraat 1107 Amsterdam 105892").as_deref(), Some("Wethouder In 't Veldstraat, 1107 Amsterdam"));
        assert_eq!(a("A2 Ribeslaan NOOTDP : 15148").as_deref(), Some("Ribeslaan"));
        assert_eq!(a("Prio 1 Hoge Rijndijk LEIDEN Ongeval wegvervoer letsel (meervoudig)").as_deref(), Some("Hoge Rijndijk, Leiden"));
        assert_eq!(a("A1 11130 Rit 163628 HA De Plataan Lagendijk Koog aan de Zaan").as_deref(), Some("Lagendijk, Koog aan de Zaan"));
        assert_eq!(a("B2 RDGG (2J) Neurologie Reinier de Graafweg DELFT : 15211").as_deref(), Some("Reinier de Graafweg, Delft"));
        assert_eq!(a("A1 Dr. H. van der Hoffplein Geleen 100012").as_deref(), Some("Dr. H. van der Hoffplein, Geleen"));
        assert_eq!(a("B2 AMBU 17205 Zevenkampse Ring 3068PZ Rotterdam ROTTDM bon 168928").as_deref(), Some("Zevenkampse Ring, 3068PZ Rotterdam"));
        assert_eq!(a("P 2 BNH-05 BR container Amsterdamseweg Velsen-Zuid 121683 121205").as_deref(), Some("Amsterdamseweg, Velsen-Zuid"));
        assert_eq!(a("P 2 BDH-03 Brandgerucht Wieringsestraat 's-Gravenhage 157130").as_deref(), Some("Wieringsestraat, 's-Gravenhage"));
        assert_eq!(a("A1 (DIA: ja) AMBU 17105 Grutto 2651ZE Berkel en Rodenrijs BERKRR bon 168922").as_deref(), Some("2651ZE Berkel"));
        assert_eq!(a("Ongeval Letsel N206 - Vogelenzangseweg Aerdenhout").as_deref(), Some("Vogelenzangseweg, Aerdenhout"));
        assert_eq!(a("A2 Oude Haagweg Burgemeester Hovylaan SGRAVH : 15341").as_deref(), Some("Oude Haagweg"));
        assert_eq!(a("A2 Veenendaal 178004"), None);
        assert_eq!(a("A1 Ambu 08123 - Nijmegen Rit 334698"), None);
        assert_eq!(a("TESTOPROEP MOB"), None);
        assert_eq!(a("A2 AMBU 17109 Nieuwe Damlaan 3119AT Schiedam SCHIDM bon 168930").as_deref(), Some("Nieuwe Damlaan, 3119AT Schiedam"));
    }

    #[test]
    fn weer() {
        let w = Weer { temp: 7.6, neerslag_mm: 0.0, wind_kmh: 14.4, windstoten_kmh: 23.8, windrichting: 71.0, code: 3 };
        assert_eq!(w.kort(), "8° bewolkt · wind 14 km/u O");
        assert_eq!(Weer { windrichting: 350.0, ..w.clone() }.windrichting_nl(), "N");
        assert_eq!(Weer { windrichting: 225.0, ..w }.windrichting_nl(), "ZW");
    }

    #[test]
    fn hectometers() {
        assert_eq!(hectometer("Prio 3 A12 Li 7,8 SGRAVH Wegverkeer verkeersstremming"), Some(("A12".into(), 78)));
        assert_eq!(hectometer("Ongeval/Wegvervoer/Letsel prio 1 Drachten A7 Li 164,7"), Some(("A7".into(), 1647)));
        assert_eq!(hectometer("Aanrijding letsel N304 - Apeldoornseweg 16,4 Hoenderloo Ede 841908"), Some(("N304".into(), 164)));
        assert_eq!(hectometer("Ongeval/Wegvervoer/Letsel prio 1 Ureterp N31 Re - Kp Drachten"), None);
        assert_eq!(hectometer("A1 Ambu 08123 - Nijmegen Rit 334698"), None);
        assert_eq!(hectometer("A2 Dorpsstraat 1,5 Ergens"), None);
        assert_eq!(hectometer("A1 A2 Li 45,3 Ongeval"), Some(("A2".into(), 453)));
    }

    #[test]
    fn postcode() {
        assert_eq!(
            postcode_plaats("A2 (DIA: ja) AMBU 17110 Piet Mondriaanpad 3202EZ Spijkenisse SPIJKN bon 167467"),
            Some(("3202EZ".into(), Some("Spijkenisse".into())))
        );
        assert_eq!(postcode_plaats("P 1 Dorpsstraat 1234 AB Ergens"), Some(("1234AB".into(), Some("Ergens".into()))));
        assert_eq!(postcode_plaats("A1 AMBU 17110 bon 167467"), None);
        assert_eq!(postcode_plaats("Rit 0123AB"), None);
    }
}
