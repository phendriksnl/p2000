//! Gedeelde P2000-typen voor de service op de CoreMP135 (`p2000coremp135`), de webserver
//! (`p2000-web`) en de WebAssembly-frontend (`p2000-ui`). Geen platformafhankelijke dependencies,
//! zodat dit crate ook naar `wasm32-unknown-unknown` compileert.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub mod afkortingen;
pub mod api;
pub mod grenzen;
pub mod incident;
// Coördinaten als 6.2831 zijn geen benadering van TAU (gegenereerde data).
#[allow(clippy::approx_constant)]
mod grenzen_data;
pub mod regio;
pub mod vraag;
pub mod zoek;
// Gegenereerde woonplaatsenlijst is bewust één grote const-array.
#[allow(clippy::large_const_arrays)]
mod regio_data;

/// Herkent een opgeschaald/groot incident aan de meldingtekst en geeft een kort label terug.
/// Bedoeld voor "altijd pushen", ongeacht het gebruikersfilter.
pub fn opschaling(tekst: &str) -> Option<&'static str> {
    let t = tekst.to_lowercase();
    let h = |n: &str| t.contains(n);
    if ["grip 1", "grip 2", "grip 3", "grip 4", "grip1", "grip2", "grip3", "grip4", "grip-"].iter().any(|g| h(g)) {
        return Some("GRIP");
    }
    if h("zeer grote brand") {
        return Some("Zeer grote brand");
    }
    if h("grote brand") {
        return Some("Grote brand");
    }
    if h("middelbrand") || h("middel brand") {
        return Some("Middelbrand");
    }
    if h("traumahelikopter") || h("traumaheli") || h("lifeliner") || h(" mmt ") || h(" mmt") || t.starts_with("mmt") {
        return Some("MMT/traumaheli");
    }
    if h("opschaling") || h("opgeschaald") {
        return Some("Opschaling");
    }
    None
}

#[cfg(test)]
mod opschaling_tests {
    #[test]
    fn herkenning() {
        assert_eq!(super::opschaling("Prio 1 GRIP 2 Leeuwarden"), Some("GRIP"));
        assert_eq!(super::opschaling("zeer grote brand loods"), Some("Zeer grote brand"));
        assert_eq!(super::opschaling("Grote brand woning"), Some("Grote brand"));
        assert_eq!(super::opschaling("inzet MMT traumaheli"), Some("MMT/traumaheli"));
        assert_eq!(super::opschaling("A1 rit ambulance Sneek"), None);
    }
}

/// Een gedecodeerd pagerbericht zoals de decoder het levert.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page {
    #[serde(default)]
    pub v: u32,
    #[serde(default)]
    pub ts: Option<String>,
    #[serde(default)]
    pub uptime_ms: Option<u64>,
    #[serde(default)]
    pub capcodes: Vec<u32>,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub msg: String,
    #[serde(default)]
    pub frag: Option<String>,
    #[serde(default)]
    pub cycle: Option<u32>,
    #[serde(default)]
    pub frame: Option<u32>,
    #[serde(default)]
    pub rssi: Option<f32>,
    #[serde(default)]
    pub gps: Value,
    /// Onbekende/toekomstige velden worden ongewijzigd doorgegeven.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Bericht zoals het via `<prefix>/<node>/msg` gepubliceerd wordt.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub node: String,
    /// Lokale ontvangsttijd op de node (RFC 3339).
    pub received_at: String,
    /// Heuristische discipline: ambulance / brandweer / politie / knrm / onbekend.
    pub discipline: String,
    pub prio: Prio,
    #[serde(flatten)]
    pub page: Page,
}

/// Prioriteit, afgeleid uit de berichttekst (heuristiek).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Prio {
    /// A0/A1/P1: met spoed
    High,
    /// A2/P2
    Medium,
    /// B/P3 e.d.
    Low,
    Unknown,
}

/// Heuristische indeling naar discipline en prioriteit op basis van gangbare P2000-teksten.
/// Bewust simpel; capcode-tabellen kunnen later toegevoegd worden.
pub fn classify(msg: &str) -> (&'static str, Prio) {
    let m = msg.trim_start();
    let up = m.to_uppercase();
    let word0 = up.split_whitespace().next().unwrap_or("");

    // Ambulance: A0/A1/A2/B1/B2 aan het begin
    match word0 {
        "A0" | "A1" => return ("ambulance", Prio::High),
        "A2" => return ("ambulance", Prio::Medium),
        "B" | "B1" | "B2" => return ("ambulance", Prio::Low),
        _ => {}
    }
    // Brandweer: "P 1", "P1", "PRIO 1", "PRIO1"
    for (pat, prio) in [
        ("P 1", Prio::High),
        ("P1 ", Prio::High),
        ("PRIO 1", Prio::High),
        ("PRIO1", Prio::High),
        ("P 2", Prio::Medium),
        ("P2 ", Prio::Medium),
        ("PRIO 2", Prio::Medium),
        ("PRIO2", Prio::Medium),
        ("P 3", Prio::Low),
        ("P3 ", Prio::Low),
        ("PRIO 3", Prio::Low),
        ("PRIO3", Prio::Low),
    ] {
        if up.starts_with(pat) {
            return ("brandweer", prio);
        }
    }
    if up.contains("AMBU") {
        let p = if up.contains("SPOED") { Prio::High } else { Prio::Unknown };
        return ("ambulance", p);
    }
    if up.contains("BRANDWEER") || up.contains(" BRT") || up.contains("BRAND ") {
        return ("brandweer", Prio::Unknown);
    }
    if word0.starts_with("POL") || up.contains("POLITIE") {
        return ("politie", Prio::Unknown);
    }
    if up.contains("KNRM") || up.contains("REDDINGSBOOT") {
        return ("knrm", Prio::Unknown);
    }
    ("onbekend", Prio::Unknown)
}

/// Test- of proefoproep (`TESTOPROEP MOB`, `Wekelijks proefalarm ...`, `test`): geen incident.
pub fn is_test(msg: &str) -> bool {
    let l = msg.trim().to_lowercase();
    l.starts_with("testoproep")
        || l.starts_with("testmelding")
        || ["proefalarm", "oefalarm", "systeemtest", "oproep mob"].iter().any(|w| l.contains(w))
        || l == "test"
        || ["test ", "test,", "test!", "test:", "test."].iter().any(|p| l.starts_with(p))
}

impl Prio {
    pub fn as_str(self) -> &'static str {
        match self {
            Prio::High => "high",
            Prio::Medium => "medium",
            Prio::Low => "low",
            Prio::Unknown => "unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes() {
        assert_eq!(classify("A2 (DIA: ja) AMBU 17110 Piet"), ("ambulance", Prio::Medium));
        assert_eq!(classify("A1 Ulvenhout"), ("ambulance", Prio::High));
        assert_eq!(classify("P 1 BDH-01 Gebouwbrand"), ("brandweer", Prio::High));
        assert_eq!(classify("SPOED AMBU"), ("ambulance", Prio::High));
        assert_eq!(classify("afd Chir."), ("onbekend", Prio::Unknown));
        assert!(is_test("TESTOPROEP MOB") && is_test("Test, goede dienst") && is_test("Wekelijks proefalarm Veiligheidsregio Hollands Midden."));
        assert!(is_test("Test!") && is_test("Testmelding kazerne Ergens"));
        assert!(is_test("P 2 BXX-01 (GRIP 1) (Systeemtest)"));
        assert!(is_test("Oefalarm ochtend brandweer Ergens") && is_test("?STOPROEP MOB"));
        assert!(!is_test("A1 Testelt") && !is_test("P 2 Brandmelding Testweg Ergens"));
    }
}
