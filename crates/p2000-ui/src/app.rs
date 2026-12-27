use std::collections::BTreeMap;
use std::sync::mpsc::{channel, Receiver, Sender};

use chrono::{DateTime, Local, Utc};
use egui::{Color32, Pos2, RichText, Stroke};
use p2000_model::api::{adres, diep_link, voeg_in, Actie, Heli, Inzet, LiveEvent, Melding, NodeStatus, QueryUitkomst, Stats};
use p2000_model::{regio, Prio};
use p2000_model::vraag::Vraag;
use p2000_model::zoek::Zoek;
use serde::{Deserialize, Serialize};
use walkers::{lon_lat, HttpTiles, Map, MapMemory, Plugin, Position, Projector};

use crate::geo::{self, Geocoder, Uitkomst};
use crate::kaartlagen::{Grenzen, Laag};
use crate::replay::{self, Replay};
use crate::api_docs::ApiDocs;
use crate::builder::Builder;
use crate::tabel::{open_popup, KaartPopup, Kaartzaken, Query, Tabel};

const DISCIPLINES: [&str; 5] = ["ambulance", "brandweer", "politie", "knrm", "onbekend"];
const PRIOS: [(Prio, &str); 4] =
    [(Prio::High, "A1/P1"), (Prio::Medium, "A2/P2"), (Prio::Low, "B/P3"), (Prio::Unknown, "overig")];
const PAGINA: u32 = 200;
/// Ingebouwde feeds voor de wallboard-ticker (naam, URL); aan/uit te vinken in de instellingen.
const STANDAARD_FEEDS: [(&str, &str); 5] = [
    ("NOS Nieuws", "https://feeds.nos.nl/nosnieuwsalgemeen"),
    ("NOS Binnenland", "https://feeds.nos.nl/nosnieuwsbinnenland"),
    ("NOS Sport", "https://feeds.nos.nl/nossportalgemeen"),
    ("NU.nl", "https://www.nu.nl/rss/Algemeen"),
    ("Tweakers", "https://feeds.feedburner.com/tweakers/mixed"),
];
/// Zonder regiofilter minstens zoveel meldingen laden (±8 uur landelijk), zodat ook rustige regio's zichtbaar zijn.
const KAART_MIN: usize = 800;
/// Zonder update van de node na deze tijd: offline.
const NODE_TIMEOUT_S: i64 = 90;

pub fn discipline_kleur(d: &str) -> Color32 {
    match d {
        "ambulance" => Color32::from_rgb(250, 200, 20),
        "brandweer" => Color32::from_rgb(230, 57, 70),
        "politie" => Color32::from_rgb(40, 110, 230),
        "knrm" => Color32::from_rgb(255, 140, 0),
        _ => Color32::from_gray(140),
    }
}

pub fn prio_kleur(p: Prio) -> Color32 {
    match p {
        Prio::High => Color32::from_rgb(220, 40, 40),
        Prio::Medium => Color32::from_rgb(235, 140, 30),
        Prio::Low => Color32::from_rgb(70, 160, 90),
        Prio::Unknown => Color32::from_gray(110),
    }
}

/// Filter, bewaard in de browser (eframe-persistence).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Filter {
    zoek: String,
    disciplines: Vec<String>,
    prios: Vec<Prio>,
    /// Veiligheidsregio's; leeg = alle.
    regios: Vec<u8>,
    /// Testoproepen (TESTOPROEP MOB, proefalarm) tonen.
    testen: bool,
    /// Soorten incident (codes); leeg = alle.
    incidenten: Vec<String>,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            zoek: String::new(),
            disciplines: DISCIPLINES.iter().map(|s| s.to_string()).collect(),
            prios: PRIOS.iter().map(|(p, _)| *p).collect(),
            regios: Vec::new(),
            testen: false,
            incidenten: Vec::new(),
        }
    }
}

/// Uitleg van de zoeksyntax (`p2000_model::zoek`), als tooltip bij het zoekveld.
const ZOEK_UITLEG: &str = "Zoekt in de tekst en de eenheden (hoofdletters maken niet uit; een getal = ook capcode).\n\
    spatie of &&  = allebei\n\
    | of ||       = een van beide (EN gaat vóór OF)\n\
    !woord        = juist niet\n\
    ( … )         = groeperen,  \"…\" = letterlijke woordgroep\n\n\
    Voorbeeld: mmt (uithoorn | amstelveen) || traumaheli ouderkerk";

impl Filter {
    /// Aantal actieve filteronderdelen ten opzichte van standaard (voor badge op mobiele filterknop).
    fn aantal_actief(&self) -> usize {
        let mut n = 0;
        if !self.zoek.trim().is_empty() {
            n += 1;
        }
        if self.disciplines.len() < DISCIPLINES.len() {
            n += 1;
        }
        if self.prios.len() < PRIOS.len() {
            n += 1;
        }
        if !self.regios.is_empty() {
            n += 1;
        }
        if !self.incidenten.is_empty() {
            n += 1;
        }
        if self.testen {
            n += 1;
        }
        n
    }

    /// Zelfde voorwaarden als de server (`p2000-web` db::meldingen), voor live binnenkomende meldingen.
    fn past(&self, m: &Melding) -> bool {
        // Zoekexpressie (EN/OF/NIET, haakjes); een getal matcht ook op capcode
        let past_zoek = Zoek::parse(&self.zoek).is_none_or(|z| z.past_melding(m));
        past_zoek
            && self.disciplines.iter().any(|d| *d == m.discipline)
            && self.prios.contains(&m.prio)
            && (self.regios.is_empty() || m.regio.is_some_and(|r| self.regios.contains(&r)))
            && (self.testen || !m.test)
            && (self.incidenten.is_empty() || m.incident.as_ref().is_some_and(|i| self.incidenten.contains(i)))
    }

    /// SurrealQL-voorwaarde die overeenkomt met dit filter (voor de Tabel-live query); "true" = alles.
    /// Spiegelt de serverlogica van `db::meldingen`.
    fn to_waar(&self) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"));
        let mut w: Vec<String> = Vec::new();
        if let Some(z) = Zoek::parse(&self.zoek) {
            w.push(z.sql(&mut |t| q(t)));
        }
        if self.disciplines.len() < DISCIPLINES.len() {
            if self.disciplines.is_empty() {
                w.push("false".into());
            } else {
                w.push(format!("discipline IN [{}]", self.disciplines.iter().map(|d| q(d)).collect::<Vec<_>>().join(", ")));
            }
        }
        if self.prios.len() < PRIOS.len() {
            if self.prios.is_empty() {
                w.push("false".into());
            } else {
                w.push(format!("prio IN [{}]", self.prios.iter().map(|p| q(p.as_str())).collect::<Vec<_>>().join(", ")));
            }
        }
        if !self.regios.is_empty() {
            w.push(format!("regio IN [{}]", self.regios.iter().map(u8::to_string).collect::<Vec<_>>().join(", ")));
        }
        if !self.testen {
            w.push("test != true".into());
        }
        if !self.incidenten.is_empty() {
            w.push(format!("incident IN [{}]", self.incidenten.iter().map(|i| q(i)).collect::<Vec<_>>().join(", ")));
        }
        if w.is_empty() {
            "true".into()
        } else {
            w.join(" AND ")
        }
    }

    fn query(&self, limit: u32, voor: Option<&str>, na: Option<&str>) -> String {
        let mut q = vec![format!("limit={limit}")];
        if let Some(v) = voor {
            q.push(format!("voor={}", geo::urlencode(v)));
        }
        if let Some(n) = na {
            q.push(format!("na={}", geo::urlencode(n)));
        }
        if !self.zoek.trim().is_empty() {
            q.push(format!("zoek={}", geo::urlencode(self.zoek.trim())));
        }
        if self.disciplines.len() < DISCIPLINES.len() {
            // Leeg filter: niets tonen, maar de server kent geen "niets" -> onmogelijke waarde
            let d = if self.disciplines.is_empty() { "-".into() } else { self.disciplines.join(",") };
            q.push(format!("discipline={}", geo::urlencode(&d)));
        }
        if self.prios.len() < PRIOS.len() {
            let p: Vec<&str> = self.prios.iter().map(|p| p.as_str()).collect();
            let p = if p.is_empty() { "-".into() } else { p.join(",") };
            q.push(format!("prio={}", geo::urlencode(&p)));
        }
        if !self.regios.is_empty() {
            let r: Vec<String> = self.regios.iter().map(u8::to_string).collect();
            q.push(format!("regio={}", geo::urlencode(&r.join(","))));
        }
        if !self.testen {
            q.push("test=false".into());
        }
        if !self.incidenten.is_empty() {
            q.push(format!("incident={}", geo::urlencode(&self.incidenten.join(","))));
        }
        q.join("&")
    }
}

pub enum Inbox {
    Lijst { generatie: u64, erbij: bool, r: Result<Vec<Melding>, String> },
    Nodes(Result<Vec<NodeStatus>, String>),
    Stats(Result<Stats, String>),
    Geo(String, Uitkomst),
    Query(Result<Vec<QueryUitkomst>, String>),
    Builder(Result<Vec<serde_json::Value>, String>),
    Bundel(String, Result<Vec<Melding>, String>),
    Replay { generatie: u64, r: Result<Vec<Melding>, String> },
    Helis(Result<Vec<Heli>, String>),
    Lopend(Result<Vec<Inzet>, String>),
    /// Diep-link vanuit een deelpagina (#melding=/#incident=): melding(en) om te openen.
    Diep { incident: Option<String>, r: Result<Vec<Melding>, String> },
    /// Resultaat van een "Voer uit" in de API-tab.
    ApiRun { url: String, r: Result<String, String> },
    /// Externe feed-items voor de wallboard-ticker.
    Feed(Result<Vec<FeedItem>, String>),
    /// RainViewer-radarinfo (host + beschikbare frames).
    Radar(Result<RadarInfo, String>),
    /// Optionele opstelpunten/masten (`/api/masten`).
    Masten(Result<Vec<Mast>, String>),
    /// Exacte brandweerkazernes (`/api/kazernes`, OpenStreetMap).
    Kazernes(Result<Vec<(f64, f64, String)>, String>),
    /// Ziekenhuizen en SEH (`/api/ziekenhuizen`, OpenStreetMap).
    Ziekenhuizen(Result<Vec<(f64, f64, String, bool)>, String>),
    /// Politiebureaus (`/api/politie`, OpenStreetMap).
    Politie(Result<Vec<(f64, f64, String)>, String>),
    /// KNRM- en reddingsstations (`/api/redding`, OpenStreetMap).
    Redding(Result<Vec<(f64, f64, String)>, String>),
    /// Open-Meteo wind- en neerslagrooster over Nederland (Windy-stijl vectorlaag).
    Wind(Result<crate::wind::WindVeld, String>),
    /// Open-Meteo luchtkwaliteit (PM2.5, PM10, NO₂, European AQI).
    Lucht(Result<crate::lagen::LuchtVeld, String>),
    /// Live verkeer/files (`/api/verkeer`).
    Verkeer(Result<Vec<crate::lagen::VerkeerPunt>, String>),
    /// KNMI weerwaarschuwingen (`/api/waarschuwingen`).
    Waarschuwingen(Result<Vec<crate::lagen::Waarschuwing>, String>),
}

/// Optioneel opstelpunt/zendmast voor de kaartlaag (uit `/api/masten`).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Mast {
    pub naam: String,
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub soort: String,
    #[serde(default)]
    pub hoogte_m: Option<f64>,
    #[serde(default)]
    pub notitie: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct FeedItem {
    pub titel: String,
    pub bron: String,
    #[serde(default)]
    pub inhoud: String,
    #[serde(default)]
    pub afbeelding: String,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct RadarInfo {
    pub host: String,
    pub radar: RadarFrames,
}
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RadarFrames {
    #[serde(default)]
    pub past: Vec<RadarFrame>,
    #[serde(default)]
    pub nowcast: Vec<RadarFrame>,
}
#[derive(Debug, Clone, serde::Deserialize)]
pub struct RadarFrame {
    pub path: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Tab {
    Live,
    Lopend,
    Tabel,
    /// Query Builder (klikken) en vrije SurrealQL in één tab; oude opgeslagen "Query" komt hier ook uit.
    #[serde(alias = "Query")]
    Builder,
    Kaart,
    Statistiek,
    Api,
}

const TABS: [(Tab, &str); 7] = [
    (Tab::Live, "Meldingen"),
    (Tab::Lopend, "Nu bezig"),
    (Tab::Tabel, "Tabel"),
    (Tab::Builder, "Query Builder"),
    (Tab::Kaart, "Kaart"),
    (Tab::Statistiek, "Statistiek"),
    (Tab::Api, "API"),
];

/// Tabbladen (één scherm tegelijk) of vensters (los, naast elkaar, zoals de demo op egui.rs).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Weergave {
    Tabbladen,
    Vensters,
}

enum Verbinding {
    Bezig(ewebsock::WsSender, ewebsock::WsReceiver),
    /// De zender wordt niet gebruikt maar moet blijven bestaan: droppen sluit de verbinding.
    Open(#[allow(dead_code)] ewebsock::WsSender, ewebsock::WsReceiver),
    /// Wacht tot `f64` (egui-tijd) en verbindt dan opnieuw.
    Weg(f64, String),
}

/// Pushfilter voor de native Android-app: welke meldingen een FCM-notificatie geven.
/// `prio` is een drempel: 1 = alleen prio 1, 2 = prio 1 en 2, 3 = alles. Leeg `regios`/`disciplines` = alle.
fn aan() -> bool {
    true
}

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct PushInstelling {
    regios: Vec<u8>,
    disciplines: Vec<String>,
    prio: u8,
    /// Vrije tekst (bijv. "amstelveen" of "boelelaan"); leeg = geen tekstfilter.
    #[serde(default)]
    tekst: String,
    /// Capcodes om altijd te volgen (eigen kazerne/post), ongeacht het filter.
    #[serde(default)]
    capcodes: Vec<u32>,
    /// Altijd melden bij een groot/opgeschaald incident.
    #[serde(default = "aan")]
    opschaling: bool,
}
impl Default for PushInstelling {
    fn default() -> Self {
        // Standaard zoals de app tot nu toe registreerde: Fryslân (regio 2), alle disciplines, alle prio's.
        Self { regios: vec![2], disciplines: Vec::new(), prio: 3, tekst: String::new(), capcodes: Vec::new(), opschaling: true }
    }
}

// --- Android: FCM-token en pushfilter delen met de Kotlin-laag via bestanden in de app-map ---
#[cfg(target_os = "android")]
static PUSH_DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();

/// Door `android_main` gezet: de interne datamap van de app (voor `fcm_token.txt` en `push_filter.json`).
#[cfg(target_os = "android")]
pub fn zet_push_dir(p: Option<std::path::PathBuf>) {
    let _ = PUSH_DIR.set(p);
}

/// De map waar Kotlin `getFilesDir()` schrijft. `internal_data_path()` is op sommige toestellen de
/// bovenliggende datamap; dan zit de echte files-map eronder. We kiezen de map die bestaat.
#[cfg(target_os = "android")]
fn android_files_dir() -> Option<std::path::PathBuf> {
    let base = PUSH_DIR.get().and_then(|o| o.clone())?;
    let files = base.join("files");
    Some(if files.is_dir() { files } else { base })
}

pub struct App {
    basis: String,
    tx: Sender<Inbox>,
    rx: Receiver<Inbox>,
    ws: Verbinding,

    meldingen: Vec<Melding>,
    /// Meldingen uit een diep-link (#melding=/#incident=, push): blijven in de lijst na herladen.
    diep_vast: Vec<Melding>,
    /// Laatst geopende diep-link uit de hash, om een wijziging te zien.
    diep_hash: Option<(Option<String>, String)>,
    /// Wanneer een melding (id) live binnenkwam, voor de oplichtende achtergrond.
    vers: BTreeMap<String, f64>,
    nodes: BTreeMap<String, NodeStatus>,
    stats: Option<Stats>,
    stats_uren: u32,
    stats_gehaald: f64,
    fout: Option<String>,

    filter: Filter,
    filter_gewijzigd: Option<f64>,
    generatie: u64,
    laden: bool,
    alles_geladen: bool,
    /// Maximaal aantal meldingen dat in de lijst wordt getoond (kaart toont alle geladen meldingen).
    lijst_limiet: usize,
    /// Laatst gemeten kaarthoogte per melding-id en uitgeklapte toestand, voor virtualisatie in `lijst()`.
    lijst_hoogtes: BTreeMap<String, (bool, f32)>,

    tab: Tab,
    weergave: Weergave,
    /// Open vensters in de weergave `Vensters`.
    vensters: Vec<Tab>,
    tabel: Tabel,
    query: Query,
    builder: Builder,
    /// Query Builder-tab in SurrealQL-modus (anders: klikken).
    builder_sql: bool,
    /// RSS-link onder de filters getoond.
    rss_tonen: bool,
    api: ApiDocs,
    popups: Vec<KaartPopup>,
    geselecteerd: Option<String>,
    geo: Geocoder,
    tegels: HttpTiles,
    /// PDOK Luchtfoto-achtergrond (optioneel, werkt op diepe zoom ~8 cm/px).
    luchtfoto_tegels: HttpTiles,
    luchtfoto: bool,
    kaart: MapMemory,
    kaartlaag: Laag,
    /// Open incidentvensters: bundel-id en (zodra geladen) de meldingen.
    bundels: Vec<(String, Option<Result<Vec<Melding>, String>>)>,
    replay: Replay,
    /// Helikopters boven NL (ADS-B), live via de WebSocket.
    helis: Vec<Heli>,
    helis_tonen: bool,
    /// Lopende incidenten (Nu bezig), periodiek opgehaald.
    lopend: Vec<Inzet>,
    lopend_gehaald: f64,
    /// Tijdvenster in minuten voor "Nu bezig" (15, 30, 60 of 180).
    lopend_minuten: u32,
    /// Snel-filter op "Nu bezig": 0 = alle, 1 = grote inzet, 2 = multi-discipline.
    lopend_filter: u8,
    /// Op smalle schermen: filters als mobiel sheet i.p.v. vaste zijbalk.
    filters_venster: bool,
    /// Op smalle schermen: het "Meer"-sheet (Tabel, Query Builder, API, ontvangers, thema).
    meer_venster: bool,
    /// Op brede schermen: de filterzijbalk ingeklapt (meer ruimte voor lijst/tabel/kaart).
    filters_dicht: bool,
    /// Tijd van de laatste deel-actie (legacy; vervangen door `toasts`).
    deel_tijd: Option<f64>,
    /// Korte meldingen onderin (SkirmTAK-stijl).
    toasts: Vec<crate::stijl::Toast>,
    /// Inklapbare linker navigatiezijbalk (compact = alleen iconen).
    nav_compact: bool,
    /// Optionele opstelpunten/masten (`/api/masten`) + schakelaar op de kaart.
    masten: Vec<Mast>,
    masten_tonen: bool,
    masten_gehaald: bool,
    /// Exacte brandweerkazernes (`/api/kazernes`, OpenStreetMap).
    kazernes: Vec<(f64, f64, String)>,
    kazernes_tonen: bool,
    kazernes_gehaald: bool,
    /// Ziekenhuizen en SEH (`/api/ziekenhuizen`, OpenStreetMap).
    ziekenhuizen: Vec<(f64, f64, String, bool)>,
    ziekenhuizen_tonen: bool,
    ziekenhuizen_gehaald: bool,
    /// Politiebureaus (`/api/politie`, OpenStreetMap).
    politie: Vec<(f64, f64, String)>,
    politie_tonen: bool,
    politie_gehaald: bool,
    /// KNRM- en reddingsstations (`/api/redding`, OpenStreetMap).
    redding: Vec<(f64, f64, String)>,
    redding_tonen: bool,
    redding_gehaald: bool,
    /// Pushfilter (Android): welke meldingen een notificatie geven.
    push: PushInstelling,
    /// Instellingenvenster voor de push openklappen.
    push_venster: bool,
    /// Bewerkbare tekst voor de te volgen capcodes (komma-gescheiden).
    push_capcodes_in: String,
    /// Of het pushfilter bij deze start al één keer met de server is gesynchroniseerd (Android).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    push_gesynct: bool,
    /// Opgeslagen filters (naam → filter), om snel tussen te wisselen.
    filter_presets: Vec<(String, Filter)>,
    /// Invoer voor het bewaren van een nieuw filter.
    preset_naam: String,
    /// "In de buurt": alleen meldingen binnen een straal van de eigen locatie (web).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    buurt: bool,
    buurt_straal_km: f64,
    /// Eigen locatie (lat, lon) uit de browser; alleen op het web.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    mijn_positie: Option<(f64, f64)>,
    /// Of de browser-geolocatie al is gestart (web).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    buurt_gestart: bool,
    /// Scanner-modus: geluid bij een nieuwe passende melding (web).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    scanner: bool,
    /// Scanner leest de melding ook hardop voor (text-to-speech, web).
    scanner_spreek: bool,
    /// Warmtekaart-laag op de kaart (dichtheid van meldingen).
    warmtekaart: bool,
    /// Legenda van de iconen op de kaart open.
    legenda: bool,
    /// Inklapbare kaartlagen-kaart linksboven op de kaart.
    kaart_paneel_open: bool,
    /// Textuur van de warmtekaart (blijft tussen frames bestaan zodat hij geldig is bij het tekenen).
    warmte_tex: Option<egui::TextureHandle>,
    /// Buienradar-overlay (RainViewer) op de kaart.
    buienradar: bool,
    /// Windy-stijl wind- en neerslaglaag (Open-Meteo, werkt op alle zoomlagen).
    wind_tonen: bool,
    wind_veld: Option<crate::wind::WindVeld>,
    wind_gehaald: f64,
    /// OpenSeaMap vaargeul-/zeekaartoverlay.
    seamap_tegels: HttpTiles,
    seamap_tonen: bool,
    /// Luchtkwaliteit (Open-Meteo Air Quality, 6×6-rooster).
    lucht_tonen: bool,
    lucht_veld: Option<crate::lagen::LuchtVeld>,
    lucht_gehaald: f64,
    /// Steunpuntenlaag (4 Lifeliner-bases met H + posten uit de meldingen).
    steunpunten_tonen: bool,
    /// Live verkeers-/filelaag (`/api/verkeer`).
    verkeer_tonen: bool,
    verkeer_punten: Vec<crate::lagen::VerkeerPunt>,
    verkeer_gehaald: f64,
    /// KNMI weerwaarschuwingen (`/api/waarschuwingen`, vereist `KNMI_API_KEY` op de server).
    waarschuwingen_tonen: bool,
    waarschuwingen_lijst: Vec<crate::lagen::Waarschuwing>,
    waarschuwingen_gehaald: f64,
    /// Huidig RainViewer-radarpad; leeg = nog niet opgehaald.
    radar_pad: String,
    /// Tijd (egui) van de laatste radar-info-ophaal.
    radar_gehaald: f64,
    /// Tegelbron voor de radarlaag (opnieuw aangemaakt als het pad verandert).
    radar_tegels: Option<HttpTiles>,
    /// Wallboard-/narrowcasting-modus: schermvullende, grote weergave.
    wallboard: bool,
    /// Externe feeds (RSS/Atom-URL's) voor de wallboard-ticker.
    wallboard_feeds: Vec<String>,
    /// Opgehaalde feed-items (titel, bron, inhoud, afbeelding-URL) voor de ticker.
    wallboard_items: Vec<(String, String, String, String)>,
    /// Hoe vaak de ticker naar het volgende bericht springt (seconden).
    wallboard_ticker_sec: f64,
    /// Tijd (egui) van de laatste feed-ophaal.
    wallboard_feed_gehaald: f64,
    /// Invoerveld om een feed toe te voegen.
    wallboard_feed_in: String,
    /// Wallboard-instellingenvenster (feeds beheren) open.
    wallboard_instel: bool,
    /// Filtervenster op de wallboard open.
    wallboard_filter_open: bool,
    /// Livestreams (naam, URL) voor de wallboard: YouTube-live, embed-URL of .m3u8.
    streams: Vec<(String, String)>,
    /// Welke stream getoond wordt in het zwevende videovenster (index); None = geen.
    stream_keuze: Option<usize>,
    /// Invoervelden om een stream toe te voegen.
    stream_in_naam: String,
    stream_in_url: String,
    /// Licht, donker, zachtgrijs of volgens het systeem (onthouden).
    thema_modus: crate::stijl::ThemaModus,
    /// Laatst aan de HTML doorgegeven thema (true = donker).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    html_thema: Option<bool>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, basis: Option<String>) -> Self {
        let basis = basis.unwrap_or_else(web_basis).trim_end_matches('/').to_string();
        // SkirmTAK-geïnspireerd meldkamer-palet (donker/licht/zachtgrijs) met fallback op het oude `thema`.
        let thema_modus: crate::stijl::ThemaModus = cc
            .storage
            .and_then(|s| eframe::get_value(s, "thema_modus"))
            .or_else(|| {
                cc.storage
                    .and_then(|s| eframe::get_value::<egui::ThemePreference>(s, "thema"))
                    .map(|t| match t {
                        egui::ThemePreference::Light => crate::stijl::ThemaModus::Licht,
                        egui::ThemePreference::Dark => crate::stijl::ThemaModus::Donker,
                        egui::ThemePreference::System => crate::stijl::ThemaModus::Systeem,
                    })
            })
            .unwrap_or_default();
        crate::stijl::pas_thema_toe(&cc.egui_ctx, thema_modus);
        // Afbeeldingsloaders (voor feed-thumbnails op de wallboard, via de eigen proxy).
        egui_extras::install_image_loaders(&cc.egui_ctx);
        let (tx, rx) = channel();
        let filter: Filter = cc.storage.and_then(|s| eframe::get_value(s, "filter")).unwrap_or_default();
        let tab = cc.storage.and_then(|s| eframe::get_value(s, "tab")).unwrap_or(Tab::Live);
        let weergave = cc.storage.and_then(|s| eframe::get_value(s, "weergave")).unwrap_or(Weergave::Tabbladen);
        let vensters = cc.storage.and_then(|s| eframe::get_value(s, "vensters")).unwrap_or(vec![Tab::Live, Tab::Kaart]);
        let waar: String = cc.storage.and_then(|s| eframe::get_value(s, "tabel_waar")).unwrap_or_default();
        let query: String = cc
            .storage
            .and_then(|s| eframe::get_value(s, "query"))
            .unwrap_or_else(|| "SELECT discipline, count() AS aantal FROM melding GROUP BY discipline;".into());
        let (mut tab, mut weergave, mut vensters, mut filter) = (tab, weergave, vensters, filter);
        let mut wallboard_start = false;
        // URL-hash, bijv. `#tabel` of `#vensters,tabel,kaart`: gaat voor wat in de browser bewaard is
        if let Some(h) = url_hash().filter(|h| !h.is_empty()) {
            if h.split(',').any(|d| d == "wallboard" || d == "bord") {
                wallboard_start = true;
            }
            let gekozen: Vec<Tab> = h
                .split(',')
                .filter_map(|d| TABS.iter().find(|(_, n)| n.eq_ignore_ascii_case(d) || tab_naam(d) == Some(n)).map(|t| t.0))
                .collect();
            if h.split(',').any(|d| d == "vensters") {
                weergave = Weergave::Vensters;
                if !gekozen.is_empty() {
                    vensters = gekozen;
                }
            } else if let Some(t) = gekozen.first() {
                weergave = Weergave::Tabbladen;
                tab = *t;
            }
            // Regio's, bijv. `#friesland` of `#zaanstreek,amsterdam`: alleen die regio's tonen
            let regios: Vec<u8> = h.split(',').filter_map(regio_uit_hash).collect();
            if !regios.is_empty() {
                filter.regios = regios;
            }
        }
        // Builder: bewaarde vraag, of `#builder=<q>` (deelbare link uit de Builder-export)
        let mut builder_vraag: Vraag = cc.storage.and_then(|s| eframe::get_value(s, "builder_vraag")).unwrap_or_default();
        let builder_opgeslagen: Vec<(String, Vraag)> = cc.storage.and_then(|s| eframe::get_value(s, "builder_opgeslagen")).unwrap_or_default();
        let mut builder_direct = false;
        // `#query` opent de Query Builder meteen in SurrealQL-modus (zoals de oude Query-tab)
        let builder_sql = url_hash().is_some_and(|h| h.split(',').any(|d| d == "query"));
        if let Some(q) = url_hash_raw().and_then(|h| h.split(',').find_map(|d| d.strip_prefix("builder=").map(String::from))) {
            if let Ok(v) = Vraag::van_url(&q) {
                builder_vraag = v;
                builder_direct = true;
                weergave = Weergave::Tabbladen;
                tab = Tab::Builder;
            }
        }
        let mut kaart = MapMemory::default();
        let _ = kaart.set_zoom(8.0);
        let mut app = Self {
            ws: verbind(&basis, &cc.egui_ctx),
            basis,
            tx,
            rx,
            meldingen: Vec::new(),
            diep_vast: Vec::new(),
            diep_hash: None,
            vers: BTreeMap::new(),
            nodes: BTreeMap::new(),
            stats: None,
            stats_uren: 24,
            stats_gehaald: f64::NEG_INFINITY,
            fout: None,
            filter,
            filter_gewijzigd: None,
            generatie: 0,
            laden: false,
            alles_geladen: false,
            lijst_limiet: 100,
            lijst_hoogtes: BTreeMap::new(),
            tab,
            weergave,
            vensters,
            tabel: Tabel::new(waar),
            query: Query::new(query),
            builder: Builder::new(builder_vraag, builder_opgeslagen),
            builder_sql,
            rss_tonen: false,
            api: ApiDocs::default(),
            popups: Vec::new(),
            geselecteerd: None,
            geo: Geocoder::default(),
            tegels: maak_tegels(cc.egui_ctx.clone()),
            luchtfoto_tegels: maak_luchtfoto_tegels(cc.egui_ctx.clone()),
            luchtfoto: cc.storage.and_then(|s| eframe::get_value(s, "luchtfoto")).unwrap_or(false),
            kaart,
            kaartlaag: cc.storage.and_then(|s| eframe::get_value(s, "kaartlaag")).unwrap_or_default(),
            bundels: Vec::new(),
            replay: Replay::default(),
            helis: Vec::new(),
            helis_tonen: cc.storage.and_then(|s| eframe::get_value(s, "helis")).unwrap_or(true),
            lopend: Vec::new(),
            lopend_gehaald: f64::NEG_INFINITY,
            lopend_minuten: 30,
            lopend_filter: 0,
            filters_venster: false,
            meer_venster: false,
            filters_dicht: cc.storage.and_then(|st| eframe::get_value(st, "filters_dicht")).unwrap_or(false),
            deel_tijd: None,
            toasts: Vec::new(),
            nav_compact: cc.storage.and_then(|st| eframe::get_value(st, "nav_compact")).unwrap_or(false),
            masten: Vec::new(),
            masten_tonen: cc.storage.and_then(|st| eframe::get_value(st, "masten_tonen")).unwrap_or(false),
            masten_gehaald: false,
            kazernes: Vec::new(),
            kazernes_tonen: cc.storage.and_then(|st| eframe::get_value(st, "kazernes_tonen")).unwrap_or(false),
            kazernes_gehaald: false,
            ziekenhuizen: Vec::new(),
            ziekenhuizen_tonen: cc.storage.and_then(|st| eframe::get_value(st, "ziekenhuizen_tonen")).unwrap_or(false),
            ziekenhuizen_gehaald: false,
            politie: Vec::new(),
            politie_tonen: cc.storage.and_then(|st| eframe::get_value(st, "politie_tonen")).unwrap_or(false),
            politie_gehaald: false,
            redding: Vec::new(),
            redding_tonen: cc.storage.and_then(|st| eframe::get_value(st, "redding_tonen")).unwrap_or(false),
            redding_gehaald: false,
            push: cc.storage.and_then(|st| eframe::get_value(st, "push")).unwrap_or_else(laad_push_fallback),
            push_venster: false,
            push_capcodes_in: String::new(),
            push_gesynct: false,
            filter_presets: cc.storage.and_then(|st| eframe::get_value(st, "filter_presets")).unwrap_or_default(),
            preset_naam: String::new(),
            buurt: false,
            buurt_straal_km: cc.storage.and_then(|st| eframe::get_value(st, "buurt_straal_km")).unwrap_or(10.0),
            mijn_positie: None,
            buurt_gestart: false,
            scanner: false,
            scanner_spreek: cc.storage.and_then(|st| eframe::get_value(st, "scanner_spreek")).unwrap_or(false),
            warmtekaart: cc.storage.and_then(|st| eframe::get_value(st, "warmtekaart")).unwrap_or(false),
            legenda: false,
            kaart_paneel_open: cc.storage.and_then(|st| eframe::get_value(st, "kaart_paneel_open")).unwrap_or(false),
            warmte_tex: None,
            buienradar: cc.storage.and_then(|st| eframe::get_value(st, "buienradar")).unwrap_or(false),
            wind_tonen: cc.storage.and_then(|st| eframe::get_value(st, "wind_tonen")).unwrap_or(false),
            wind_veld: None,
            wind_gehaald: f64::NEG_INFINITY,
            seamap_tegels: maak_seamap_tegels(cc.egui_ctx.clone()),
            seamap_tonen: cc.storage.and_then(|st| eframe::get_value(st, "seamap_tonen")).unwrap_or(false),
            lucht_tonen: cc.storage.and_then(|st| eframe::get_value(st, "lucht_tonen")).unwrap_or(false),
            lucht_veld: None,
            lucht_gehaald: f64::NEG_INFINITY,
            steunpunten_tonen: cc.storage.and_then(|st| eframe::get_value(st, "steunpunten_tonen")).unwrap_or(false),
            verkeer_tonen: cc.storage.and_then(|st| eframe::get_value(st, "verkeer_tonen")).unwrap_or(false),
            verkeer_punten: Vec::new(),
            verkeer_gehaald: f64::NEG_INFINITY,
            waarschuwingen_tonen: cc.storage.and_then(|st| eframe::get_value(st, "waarschuwingen_tonen")).unwrap_or(false),
            waarschuwingen_lijst: Vec::new(),
            waarschuwingen_gehaald: f64::NEG_INFINITY,
            radar_pad: String::new(),
            radar_gehaald: f64::NEG_INFINITY,
            radar_tegels: None,
            wallboard: wallboard_start,
            wallboard_feeds: cc
                .storage
                .and_then(|st| eframe::get_value(st, "wallboard_feeds"))
                .unwrap_or_else(|| vec![STANDAARD_FEEDS[0].1.to_string()]),
            wallboard_items: Vec::new(),
            wallboard_ticker_sec: cc.storage.and_then(|st| eframe::get_value(st, "wallboard_ticker_sec")).unwrap_or(12.0),
            wallboard_feed_gehaald: f64::NEG_INFINITY,
            wallboard_feed_in: String::new(),
            wallboard_instel: false,
            wallboard_filter_open: false,
            streams: cc.storage.and_then(|st| eframe::get_value(st, "streams")).unwrap_or_default(),
            stream_keuze: None,
            stream_in_naam: String::new(),
            stream_in_url: String::new(),
            thema_modus,
            html_thema: None,
        };
        app.push_capcodes_in = app.push.capcodes.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", ");
        app.tabel.zichtbaar = cc.storage.and_then(|st| eframe::get_value(st, "tabel_kolommen")).unwrap_or([true; 6]);
        app.builder.direct = builder_direct;
        app.herlaad(&cc.egui_ctx);
        app.haal(&cc.egui_ctx, "/api/helikopters", Inbox::Helis);
        // Diep-link vanuit een deelpagina: de melding of het incident ophalen en op de kaart openen
        app.volg_hash(&cc.egui_ctx);
        luister_hash(&cc.egui_ctx);
        app
    }

    /// Nieuwe diep-link in de hash (bij opstart of later gewijzigd)? Dan die melding/dat incident openen.
    fn volg_hash(&mut self, ctx: &egui::Context) {
        let nu = diep_uit_hash();
        if nu == self.diep_hash {
            return;
        }
        self.diep_hash = nu.clone();
        let Some((incident, id)) = nu else { return };
        match incident {
            Some(bid) => self.haal(ctx, &format!("/api/bundel/{}", geo::urlencode(&id)), move |r| {
                Inbox::Diep { incident: Some(bid.clone()), r }
            }),
            None => self.haal(ctx, &format!("/api/melding/{}", geo::urlencode(&id)), move |r: Result<Option<Melding>, String>| {
                Inbox::Diep { incident: None, r: r.map(|o| o.into_iter().collect()) }
            }),
        }
    }

    fn haal<T: for<'de> Deserialize<'de> + 'static>(
        &self,
        ctx: &egui::Context,
        pad: &str,
        maak: impl FnOnce(Result<T, String>) -> Inbox + Send + 'static,
    ) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        ehttp::fetch(ehttp::Request::get(format!("{}{pad}", self.basis)), move |r| {
            let r = r.and_then(|r| {
                if r.ok {
                    r.json::<T>().map_err(|e| e.to_string())
                } else {
                    Err(format!("{} {}", r.status, r.status_text))
                }
            });
            let _ = tx.send(maak(r));
            ctx.request_repaint();
        });
    }

    /// Lijst opnieuw laden (na (her)verbinden of een gewijzigd filter), plus nodes.
    fn herlaad(&mut self, ctx: &egui::Context) {
        self.generatie += 1;
        self.laden = true;
        self.alles_geladen = false;
        self.lijst_limiet = 100;
        self.lijst_hoogtes.clear();
        let generatie = self.generatie;
        self.haal(ctx, &format!("/api/meldingen?{}", self.filter.query(PAGINA, None, None)), move |r| Inbox::Lijst {
            generatie,
            erbij: false,
            r,
        });
        self.haal(ctx, "/api/nodes", Inbox::Nodes);
    }

    fn meer(&mut self, ctx: &egui::Context) {
        let Some(laatste) = self.meldingen.last() else { return };
        self.laden = true;
        let generatie = self.generatie;
        let q = self.filter.query(PAGINA, Some(&laatste.tijd), None);
        self.haal(ctx, &format!("/api/meldingen?{q}"), move |r| Inbox::Lijst { generatie, erbij: true, r });
    }

    /// Replay: een pagina meldingen van de gekozen dag ophalen (eerste, of de volgende vanaf `voor`).
    fn replay_pagina(&mut self, ctx: &egui::Context, voor: Option<String>) {
        let (na, eind) = self.replay.periode();
        let q = self.filter.query(replay::PAGINA, Some(voor.as_deref().unwrap_or(&eind)), Some(&na));
        let generatie = self.replay.generatie;
        self.haal(ctx, &format!("/api/meldingen?{q}"), move |r| Inbox::Replay { generatie, r });
    }

    fn haal_stats(&mut self, ctx: &egui::Context) {
        self.stats_gehaald = ctx.input(|i| i.time);
        self.haal(ctx, &format!("/api/stats?uren={}", self.stats_uren), Inbox::Stats);
    }

    fn haal_lopend(&mut self, ctx: &egui::Context) {
        self.lopend_gehaald = ctx.input(|i| i.time);
        self.haal(ctx, &format!("/api/lopend?minuten={}", self.lopend_minuten), Inbox::Lopend);
    }

    fn verwerk(&mut self, ctx: &egui::Context) {
        while let Ok(b) = self.rx.try_recv() {
            match b {
                Inbox::Lijst { generatie, erbij, r } if generatie == self.generatie => {
                    self.laden = false;
                    match r {
                        Ok(v) => {
                            self.alles_geladen = v.len() < PAGINA as usize;
                            if erbij {
                                // Een eerder ingevoegde diep-link-melding kan ook in een oudere pagina zitten
                                self.meldingen.extend(v.into_iter().filter(|m| !self.diep_vast.iter().any(|d| d.id == m.id)));
                            } else {
                                self.meldingen = v;
                                voeg_in(&mut self.meldingen, &self.diep_vast);
                            }
                            self.fout = None;
                        }
                        Err(e) => self.fout = Some(format!("meldingen laden: {e}")),
                    }
                }
                Inbox::Lijst { .. } => {}
                Inbox::Nodes(Ok(v)) => self.nodes = v.into_iter().map(|n| (n.node.clone(), n)).collect(),
                Inbox::Nodes(Err(e)) => self.fout = Some(format!("nodes laden: {e}")),
                Inbox::Stats(r) => match r {
                    Ok(s) => self.stats = Some(s),
                    Err(e) => self.fout = Some(format!("statistiek laden: {e}")),
                },
                Inbox::Geo(term, u) => self.geo.antwoord(term, u),
                Inbox::Query(r) => self.query.antwoord(r),
                Inbox::Builder(r) => self.builder.antwoord(r),
                Inbox::Helis(Ok(v)) => self.helis = v,
                Inbox::Helis(Err(_)) => {}
                Inbox::Masten(Ok(v)) => self.masten = v,
                Inbox::Masten(Err(_)) => {}
                Inbox::Kazernes(Ok(v)) => self.kazernes = v,
                Inbox::Kazernes(Err(_)) => {}
                Inbox::Ziekenhuizen(Ok(v)) => self.ziekenhuizen = v,
                Inbox::Ziekenhuizen(Err(_)) => {}
                Inbox::Politie(Ok(v)) => self.politie = v,
                Inbox::Politie(Err(_)) => {}
                Inbox::Redding(Ok(v)) => self.redding = v,
                Inbox::Redding(Err(_)) => {}
                Inbox::Wind(Ok(v)) => self.wind_veld = Some(v),
                Inbox::Wind(Err(_)) => {}
                Inbox::Lucht(Ok(v)) => self.lucht_veld = Some(v),
                Inbox::Lucht(Err(_)) => {}
                Inbox::Verkeer(Ok(v)) => self.verkeer_punten = v,
                Inbox::Verkeer(Err(_)) => {}
                Inbox::Waarschuwingen(Ok(v)) => self.waarschuwingen_lijst = v,
                Inbox::Waarschuwingen(Err(_)) => {}
                Inbox::Lopend(Ok(v)) => self.lopend = v,
                Inbox::Lopend(Err(e)) => self.fout = Some(format!("lopende incidenten laden: {e}")),
                Inbox::Feed(Ok(v)) => {
                    for it in v {
                        self.wallboard_items.push((it.titel, it.bron, it.inhoud, it.afbeelding));
                    }
                }
                Inbox::Feed(Err(_)) => {}
                Inbox::Radar(Ok(info)) => {
                    // Nieuwste echte frame (anders de eerste nowcast); nieuwe tegelbron bij een nieuw pad.
                    if let Some(f) = info.radar.past.last().or_else(|| info.radar.nowcast.first()) {
                        if f.path != self.radar_pad {
                            self.radar_pad = f.path.clone();
                            self.radar_tegels = Some(maak_radar_tegels(info.host.clone(), f.path.clone(), ctx.clone()));
                        }
                    }
                }
                Inbox::Radar(Err(_)) => {}
                Inbox::Diep { incident, r } => match r {
                    Ok(v) if !v.is_empty() => {
                        // Ontbrekende meldingen op tijdvolgorde invoegen zodat de kaart ze toont; onthouden, want
                        // de lijst kan daarna nog (her)laden worden (eerste lading, herverbinden, filter)
                        voeg_in(&mut self.meldingen, &v);
                        self.diep_vast = v.clone();
                        if let Some(p) = v.iter().max_by(|a, b| a.tijd.cmp(&b.tijd)) {
                            self.selecteer(p.id.clone());
                            self.tab = Tab::Kaart;
                        }
                        if let Some(bid) = incident {
                            self.open_bundel(ctx, bid);
                        }
                    }
                    Ok(_) => self.fout = Some("incident niet gevonden (misschien al verlopen)".into()),
                    Err(e) => self.fout = Some(format!("incident laden: {e}")),
                },
                Inbox::ApiRun { url, r } => self.api.antwoord(url, r),
                Inbox::Bundel(id, r) => {
                    if let Some(b) = self.bundels.iter_mut().find(|b| b.0 == id) {
                        b.1 = Some(r);
                    }
                }
                Inbox::Replay { generatie, r } if generatie == self.replay.generatie => match r {
                    Ok(v) => {
                        if self.replay.pagina(v) {
                            let voor = self.replay.laatste_tijd();
                            self.replay_pagina(ctx, voor);
                        }
                    }
                    Err(e) => {
                        self.replay.laden = false;
                        self.replay.fout = Some(e);
                    }
                },
                Inbox::Replay { .. } => {}
            }
        }

        // WebSocket
        let nu = ctx.input(|i| i.time);
        let mut events = Vec::new();
        let mut opnieuw = None;
        match &mut self.ws {
            Verbinding::Bezig(_, rx) | Verbinding::Open(_, rx) => {
                while let Some(e) = rx.try_recv() {
                    events.push(e);
                }
            }
            Verbinding::Weg(wanneer, _) if nu >= *wanneer => opnieuw = Some(()),
            Verbinding::Weg(wanneer, _) => ctx.request_repaint_after(std::time::Duration::from_secs_f64(*wanneer - nu)),
        }
        if opnieuw.is_some() {
            self.ws = verbind(&self.basis, ctx);
        }
        for e in events {
            match e {
                ewebsock::WsEvent::Opened => {
                    if let Verbinding::Bezig(s, r) = std::mem::replace(&mut self.ws, Verbinding::Weg(0.0, String::new())) {
                        self.ws = Verbinding::Open(s, r);
                    }
                    // Wat tijdens de onderbreking binnenkwam
                    self.herlaad(ctx);
                }
                ewebsock::WsEvent::Message(ewebsock::WsMessage::Text(t)) => match serde_json::from_str::<LiveEvent>(&t) {
                    Ok(ev) => self.live(ev, nu),
                    Err(e) => log::warn!("live: {e}"),
                },
                ewebsock::WsEvent::Message(_) => {}
                ewebsock::WsEvent::Error(e) => self.ws = Verbinding::Weg(nu + 3.0, e),
                ewebsock::WsEvent::Closed => self.ws = Verbinding::Weg(nu + 3.0, "verbinding gesloten".into()),
            }
        }
    }

    /// Scanner-modus (web): geluid + eventueel voorlezen bij een nieuwe passende melding. Respecteert "in de buurt".
    #[cfg(target_arch = "wasm32")]
    fn scanner_alarm(&self, m: &Melding) {
        if !self.scanner {
            return;
        }
        if self.buurt {
            if let Some(mij) = self.mijn_positie {
                match m.locatie.as_ref() {
                    Some(l) if afstand_km(mij, (l.lat, l.lon)) <= self.buurt_straal_km => {}
                    _ => return,
                }
            }
        }
        js_alarm(&m.tekst, self.scanner_spreek);
    }

    fn live(&mut self, ev: LiveEvent, nu: f64) {
        match ev {
            LiveEvent::Hallo { .. } | LiveEvent::Rijen { .. } | LiveEvent::Fout { .. } => {}
            LiveEvent::Helikopters { lijst } => self.helis = lijst,
            LiveEvent::Node { status } => {
                self.nodes.insert(status.node.clone(), status);
            }
            LiveEvent::Melding { actie: Actie::Verwijderd, melding } => self.meldingen.retain(|m| m.id != melding.id),
            LiveEvent::Melding { actie, melding } => {
                if let Some(m) = self.meldingen.iter_mut().find(|m| m.id == melding.id) {
                    *m = melding;
                } else if self.filter.past(&melding) {
                    if actie == Actie::Nieuw {
                        self.vers.insert(melding.id.clone(), nu);
                        #[cfg(target_arch = "wasm32")]
                        self.scanner_alarm(&melding);
                    }
                    let pos = self.meldingen.partition_point(|m| m.tijd > melding.tijd);
                    self.meldingen.insert(pos, melding);
                }
            }
        }
        self.vers.retain(|_, t| nu - *t < 30.0);
    }
}

/// Korte namen in de URL-hash.
fn tab_naam(d: &str) -> Option<&'static str> {
    Some(match d {
        "live" | "meldingen" => "Meldingen",
        "lopend" | "bezig" | "nu-bezig" | "nubezig" => "Nu bezig",
        "tabel" => "Tabel",
        "query" | "builder" | "querybuilder" | "query-builder" => "Query Builder",
        "kaart" => "Kaart",
        "statistiek" | "stats" => "Statistiek",
        "api" | "docs" => "API",
        _ => return None,
    })
}

/// Regio uit een stuk URL-hash: nummer of (begin van) de naam, zonder spaties (`friesland`, `zaanstreek`,
/// `amsterdam`, `hollands-midden`).
fn regio_uit_hash(d: &str) -> Option<u8> {
    let d = d.trim().to_lowercase().replace([' ', '_'], "-");
    if d.len() < 4 {
        return d.parse().ok().filter(|n| (1..=25).contains(n));
    }
    regio::alle().find(|(_, n)| n.to_lowercase().replace(' ', "-").starts_with(&d)).map(|r| r.0)
}

fn url_hash() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    if let Some(h) = web_sys::window().and_then(|w| w.location().hash().ok()) {
        return Some(h.trim_start_matches('#').to_lowercase());
    }
    None
}

/// Rauwe URL-hash (hoofdlettergevoelig): nodig voor record-id's in `#melding=`/`#incident=`.
#[allow(unused)]
fn url_hash_raw() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    if let Some(h) = web_sys::window().and_then(|w| w.location().hash().ok()) {
        return Some(h.trim_start_matches('#').to_string());
    }
    None
}

/// Diep-link uit de hash (zie [`diep_link`]).
fn diep_uit_hash() -> Option<(Option<String>, String)> {
    diep_link(&url_hash_raw()?)
}

/// Web: bij een hashwijziging (link geplakt in een open tabblad) opnieuw tekenen, zodat `ui` de nieuwe
/// diep-link oppikt; egui tekent anders pas bij de volgende muis-/toetsgebeurtenis.
#[allow(unused)]
fn luister_hash(ctx: &egui::Context) {
    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        let ctx = ctx.clone();
        let f = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || ctx.request_repaint());
        if let Some(w) = web_sys::window() {
            let _ = w.add_event_listener_with_callback("hashchange", f.as_ref().unchecked_ref());
        }
        f.forget(); // leeft zo lang als de pagina
    }
}

/// Laadt op Android het bewaarde `push_filter.json` als `eframe`-storage nog leeg is, zodat een eerste start
/// na een update het bestaande pushfilter niet terugzet naar de standaardwaarden.
fn laad_push_fallback() -> PushInstelling {
    #[cfg(target_os = "android")]
    if let Some(dir) = android_files_dir() {
        if let Ok(raw) = std::fs::read_to_string(dir.join("push_filter.json")) {
            if let Ok(p) = serde_json::from_str::<PushInstelling>(&raw) {
                return p;
            }
        }
    }
    PushInstelling::default()
}

/// Kaarttegels (PDOK BRT). Op Android gebruikt walkers standaard `rustls-platform-verifier`, die eerst via JNI
/// geïnitialiseerd moet worden en anders crasht bij de eerste tegel; daarom geven we daar een eigen rustls-config
/// met webpki-roots mee.
fn maak_tegels(ctx: egui::Context) -> HttpTiles {
    let bron = geo::Brt("standaard");
    #[cfg(target_os = "android")]
    {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let opties = walkers::HttpOptions { tls: Some(tls), ..Default::default() };
        return HttpTiles::with_options(bron, opties, ctx);
    }
    #[cfg(not(target_os = "android"))]
    HttpTiles::new(bron, ctx)
}

/// Tegelbron voor OpenSeaMap (vaargeulen, boeien, havens).
fn maak_seamap_tegels(ctx: egui::Context) -> HttpTiles {
    let bron = crate::lagen::OpenSeaMap;
    #[cfg(target_os = "android")]
    {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let opties = walkers::HttpOptions { tls: Some(tls), ..Default::default() };
        return HttpTiles::with_options(bron, opties, ctx);
    }
    #[cfg(not(target_os = "android"))]
    HttpTiles::new(bron, ctx)
}

/// Tegelbron voor PDOK Luchtfoto (Actueel_orthoHR), zelfde Android-TLS-afhandeling als `maak_tegels`.
fn maak_luchtfoto_tegels(ctx: egui::Context) -> HttpTiles {
    let bron = geo::Luchtfoto;
    #[cfg(target_os = "android")]
    {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let opties = walkers::HttpOptions { tls: Some(tls), ..Default::default() };
        return HttpTiles::with_options(bron, opties, ctx);
    }
    #[cfg(not(target_os = "android"))]
    HttpTiles::new(bron, ctx)
}

/// Tegelbron voor de RainViewer-radarlaag (zelfde TLS-afhandeling als `maak_tegels`).
fn maak_radar_tegels(host: String, pad: String, ctx: egui::Context) -> HttpTiles {
    let bron = geo::Radar { host, pad };
    #[cfg(target_os = "android")]
    {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
        let opties = walkers::HttpOptions { tls: Some(tls), ..Default::default() };
        return HttpTiles::with_options(bron, opties, ctx);
    }
    #[cfg(not(target_os = "android"))]
    HttpTiles::new(bron, ctx)
}

#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = window, js_name = p2000Deel)]
    fn js_deel(url: &str);
    #[wasm_bindgen(js_namespace = window, js_name = p2000VolgLocatie)]
    fn js_volg_locatie();
    #[wasm_bindgen(js_namespace = window, js_name = p2000PosLat)]
    fn js_pos_lat() -> f64;
    #[wasm_bindgen(js_namespace = window, js_name = p2000PosLon)]
    fn js_pos_lon() -> f64;
    #[wasm_bindgen(js_namespace = window, js_name = p2000Alarm)]
    fn js_alarm(tekst: &str, spreek: bool);
    #[wasm_bindgen(js_namespace = window, js_name = p2000Klok)]
    fn js_klok() -> String;
    #[wasm_bindgen(js_namespace = window, js_name = p2000Fullscreen)]
    fn js_fullscreen();
    #[wasm_bindgen(js_namespace = window, js_name = p2000TogglePush)]
    fn js_toggle_push();
    #[wasm_bindgen(js_namespace = window, js_name = p2000SluitPush)]
    fn js_sluit_push();
    #[wasm_bindgen(js_namespace = window, js_name = p2000PushActief)]
    fn js_push_actief() -> bool;
    #[wasm_bindgen(js_namespace = window, js_name = p2000PushOpen)]
    fn js_push_open() -> bool;
    #[wasm_bindgen(js_namespace = window, js_name = p2000Video)]
    fn js_video(url: &str, x: f32, y: f32, w: f32, h: f32);
    #[wasm_bindgen(js_namespace = window, js_name = p2000VideoHide)]
    fn js_video_hide();
}

/// Afstand in kilometers tussen twee (lat, lon)-punten (haversine).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn afstand_km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let r = 6371.0_f64;
    let (la1, la2) = (a.0.to_radians(), b.0.to_radians());
    let dla = (b.0 - a.0).to_radians();
    let dlo = (b.1 - a.1).to_radians();
    let h = (dla / 2.0).sin().powi(2) + la1.cos() * la2.cos() * (dlo / 2.0).sin().powi(2);
    2.0 * r * h.sqrt().asin()
}

/// Deelt een link: op het web via het deelmenu/klembord (`window.p2000Deel`), native via het klembord.
fn deel_link(ctx: &egui::Context, url: &str) {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        js_deel(url);
    }
    #[cfg(not(target_arch = "wasm32"))]
    ctx.copy_text(url.to_string());
}

fn web_basis() -> String {
    #[cfg(target_arch = "wasm32")]
    if let Some(o) = web_sys::window().and_then(|w| w.location().origin().ok()) {
        return o;
    }
    "http://127.0.0.1:8080".into()
}

fn verbind(basis: &str, ctx: &egui::Context) -> Verbinding {
    let url = format!("{}/api/live", basis.replacen("http", "ws", 1));
    let ctx = ctx.clone();
    match ewebsock::connect_with_wakeup(url, ewebsock::Options::default(), move || ctx.request_repaint()) {
        Ok((s, r)) => Verbinding::Bezig(s, r),
        Err(e) => Verbinding::Weg(f64::NEG_INFINITY, e),
    }
}

pub fn tijd_kort(rfc: &str) -> String {
    let Ok(t) = DateTime::parse_from_rfc3339(rfc) else { return rfc.to_string() };
    let t = t.with_timezone(&Local);
    if t.date_naive() == Local::now().date_naive() {
        t.format("%H:%M:%S").to_string()
    } else {
        t.format("%d-%m %H:%M").to_string()
    }
}

fn leeftijd_s(rfc: &str) -> Option<i64> {
    let t = DateTime::parse_from_rfc3339(rfc).ok()?;
    Some((Utc::now() - t.with_timezone(&Utc)).num_seconds())
}

/// Zet `data-thema` op `<html>` (CSS-variabelen in index.html) en de kleur van de adresbalk.
#[cfg(target_arch = "wasm32")]
fn html_thema(donker: bool) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    if let Some(html) = doc.document_element() {
        let _ = html.set_attribute("data-thema", if donker { "donker" } else { "licht" });
    }
    if let Ok(Some(meta)) = doc.query_selector("meta[name=theme-color]") {
        let _ = meta.set_attribute("content", if donker { "#0c1222" } else { "#f6f3ec" });
    }
}

/// Tekstkleur die leesbaar blijft op de achtergrond: in het lichte thema worden felle kleuren (geel
/// ambulance, groen "live", amber labels) donkerder gemaakt; in het donkere thema blijft de kleur gelijk.
pub fn leesbaar(ui: &egui::Ui, kleur: Color32) -> Color32 {
    leesbaar_op(ui.visuals().dark_mode, kleur)
}

pub fn leesbaar_op(donker: bool, kleur: Color32) -> Color32 {
    if donker {
        return kleur;
    }
    let l = (0.299 * kleur.r() as f32 + 0.587 * kleur.g() as f32 + 0.114 * kleur.b() as f32) / 255.0;
    const MAX: f32 = 0.42;
    if l <= MAX {
        return kleur;
    }
    let f = MAX / l;
    Color32::from_rgb((kleur.r() as f32 * f) as u8, (kleur.g() as f32 * f) as u8, (kleur.b() as f32 * f) as u8)
}

/// Amber voor labels (soort incident, kopjes).
pub fn amber(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_rgb(230, 190, 110) } else { Color32::from_rgb(150, 90, 0) }
}

/// Achtergrond waar een verse melding even naartoe kleurt.
pub fn vers_kleur(ui: &egui::Ui) -> Color32 {
    if ui.visuals().dark_mode { Color32::from_rgb(90, 70, 20) } else { Color32::from_rgb(255, 215, 120) }
}

/// Gekleurde statusstip (getekend: `●` zit niet in de meegeleverde fonts).
pub fn stip(ui: &mut egui::Ui, kleur: Color32) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.5, kleur);
    r
}

fn badge(ui: &mut egui::Ui, tekst: &str, kleur: Color32) {
    crate::stijl::badge(ui, tekst, crate::stijl::leesbaar_op(kleur), kleur);
}

/// Meldingstekst waarbij bekende P2000-afkortingen (THV, OVD-G, OMS, ...) subtiel onderstreept zijn
/// en bij hover een korte uitleg tonen.
fn meldingtekst(ui: &mut egui::Ui, tekst: &str, grootte: f32) {
    let stukken = p2000_model::afkortingen::splits(tekst);
    if !stukken.iter().any(|s| s.afkorting.is_some()) {
        ui.label(RichText::new(tekst).size(grootte));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(0.0, 2.0);
        for s in stukken {
            match s.afkorting {
                Some(a) => {
                    ui.label(RichText::new(s.tekst).size(grootte).underline()).on_hover_ui(|ui| {
                        ui.label(RichText::new(format!("{} — {}", a.code, a.naam)).strong());
                        ui.label(RichText::new(a.categorie).small().weak());
                        ui.label(a.uitleg);
                    });
                }
                None => {
                    ui.label(RichText::new(s.tekst).size(grootte));
                }
            }
        }
    });
}

/// Markers op de kaart; klik selecteert een melding.
/// Lijnen van de posten (kazernes/standplaatsen) van de eenheden naar het incident van de gekozen melding.
struct Posten {
    lijnen: Vec<(Position, Position, String)>,
}

impl Plugin for Posten {
    fn run(self: Box<Self>, ui: &mut egui::Ui, _: &egui::Response, projector: &Projector, _: &MapMemory) {
        let painter = ui.painter();
        let kleur = Color32::from_rgb(255, 210, 90);
        for (post, doel, naam) in &self.lijnen {
            let (a, b) = (projector.project(*post).to_pos2(), projector.project(*doel).to_pos2());
            painter.add(egui::Shape::dashed_line(&[a, b], egui::Stroke::new(2.0, kleur), 8.0, 5.0));
            painter.circle(a, 5.0, Color32::from_rgb(40, 40, 40), egui::Stroke::new(2.0, kleur));
            painter.text(a + egui::vec2(8.0, -8.0), egui::Align2::LEFT_BOTTOM, naam, egui::FontId::proportional(12.0), kleur);
        }
    }
}

/// Helikopters (ADS-B): ruitje met koerslijn, naam en hoogte.
struct Helis {
    lijst: Vec<Heli>,
}

/// Optionele opstelpunten/masten (`/api/masten`): driehoekje met mastlijn en label bij inzoomen/hover.
struct Masten {
    lijst: Vec<Mast>,
}

/// Brandweerkazernes (`/api/kazernes`), politiebureaus (`/api/politie`) of reddingsstations (`/api/redding`):
/// rustige stippen uitgezoomd, afgerond blokje ingezoomd, label bij voldoende zoom of hover.
struct HulpdienstLaag {
    lijst: Vec<(f64, f64, String)>,
    kleur: Color32,
    label_zoom: f64,
    stip_zoom: f64,
}

impl Plugin for HulpdienstLaag {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, memory: &MapMemory) {
        if self.lijst.is_empty() {
            return;
        }
        let painter = ui.painter().with_clip_rect(response.rect);
        let muis = response.hover_pos();
        let zoom = memory.zoom();
        let toon_labels = zoom >= self.label_zoom;
        let stip_modus = zoom < self.stip_zoom;
        for (lat, lon, naam) in &self.lijst {
            let p = projector.project(lon_lat(*lon, *lat)).to_pos2();
            if !response.rect.expand(24.0).contains(p) {
                continue;
            }
            let hover = if stip_modus {
                painter.circle(p, 2.8, self.kleur, Stroke::new(0.6, Color32::from_black_alpha(180)));
                muis.is_some_and(|mu| mu.distance(p) < 6.0)
            } else {
                let r = if zoom >= 12.0 { 6.5 } else { 5.0 };
                let sq = egui::Rect::from_center_size(p, egui::vec2(r * 2.0, r * 2.0));
                painter.rect(sq, 2.5, self.kleur, Stroke::new(1.2, Color32::WHITE), egui::StrokeKind::Outside);
                muis.is_some_and(|mu| mu.distance(p) < r + 4.0)
            };
            if toon_labels || hover {
                let pos = p + egui::vec2(if stip_modus { 6.0 } else { 9.0 }, -7.0);
                let g = painter.layout_no_wrap(naam.clone(), egui::FontId::proportional(11.0), Color32::WHITE);
                painter.rect_filled(egui::Rect::from_min_size(pos, g.size()).expand(2.0), 3.0, Color32::from_black_alpha(185));
                painter.galley(pos, g, Color32::WHITE);
            }
        }
    }
}

/// Ziekenhuizen en SEH uit OpenStreetMap (`/api/ziekenhuizen`): kruisje met H; SEH opvallender.
struct ZiekenhuizenLaag {
    lijst: Vec<(f64, f64, String, bool)>,
}

impl Plugin for ZiekenhuizenLaag {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, memory: &MapMemory) {
        if self.lijst.is_empty() {
            return;
        }
        let painter = ui.painter().with_clip_rect(response.rect);
        let muis = response.hover_pos();
        let zoom = memory.zoom();
        let toon_labels = zoom >= 11.5;
        let blauw = Color32::from_rgb(38, 118, 220);
        let seh_rood = Color32::from_rgb(220, 58, 62);
        for (lat, lon, naam, seh) in &self.lijst {
            let p = projector.project(lon_lat(*lon, *lat)).to_pos2();
            if !response.rect.expand(24.0).contains(p) {
                continue;
            }
            let r = if *seh { if zoom >= 11.0 { 9.0 } else { 6.5 } } else { if zoom >= 11.0 { 6.5 } else { 4.5 } };
            let fill = if *seh { seh_rood } else { blauw };
            painter.circle(p, r, fill, Stroke::new(1.3, Color32::WHITE));
            if r >= 6.0 {
                let g = painter.layout_no_wrap("H".into(), egui::FontId::proportional(r * 1.25), Color32::WHITE);
                painter.galley(p - g.size() / 2.0, g, Color32::WHITE);
            }
            let hover = muis.is_some_and(|mu| mu.distance(p) < r + 4.0);
            if toon_labels || hover {
                let lbl = if *seh { format!("{naam} (SEH)") } else { naam.clone() };
                let pos = p + egui::vec2(r + 4.0, -7.0);
                let g = painter.layout_no_wrap(lbl, egui::FontId::proportional(11.0), Color32::WHITE);
                painter.rect_filled(egui::Rect::from_min_size(pos, g.size()).expand(2.0), 3.0, Color32::from_black_alpha(185));
                painter.galley(pos, g, Color32::WHITE);
            }
        }
    }
}

impl Plugin for Masten {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, memory: &MapMemory) {
        if self.lijst.is_empty() {
            return;
        }
        let tex = crate::iconen::textuur(ui.ctx());
        let mast_idx = crate::iconen::index("mast");
        let painter = ui.painter().with_clip_rect(response.rect);
        let muis = response.hover_pos();
        let zoom = memory.zoom();
        let toon_labels = zoom >= 12.0;
        let stip_modus = zoom < 9.5;
        let schijf = Color32::from_rgb(0x1f, 0x29, 0x33);
        let ring = Color32::from_rgb(0xf2, 0xa5, 0x41);
        let straal = if zoom >= 11.5 { 11.5 } else { 8.5 };
        for m in &self.lijst {
            let p = projector.project(lon_lat(m.lon, m.lat)).to_pos2();
            if !response.rect.expand(24.0).contains(p) {
                continue;
            }
            let hover = if stip_modus {
                // Uitgezoomd: rustige stippen i.p.v. 608 grote schijven door elkaar
                painter.circle(p, 3.2, ring, Stroke::new(0.8, Color32::from_black_alpha(180)));
                muis.is_some_and(|mu| mu.distance(p) < 7.0)
            } else {
                // Donkere schijf met amber rand en eigen zendmast-icoon (vakwerkmast + radiogolven)
                painter.circle(p, straal, schijf, Stroke::new(1.6, ring));
                crate::iconen::teken(&painter, &tex, mast_idx, egui::Rect::from_center_size(p, egui::vec2(straal * 1.45, straal * 1.45)), Color32::WHITE);
                muis.is_some_and(|mu| mu.distance(p) < straal + 4.0)
            };
            if toon_labels || hover {
                let h = m.hoogte_m.map(|v| format!(" · {v:.0} m")).unwrap_or_default();
                let s = if m.soort.is_empty() { String::new() } else { format!(" ({})", m.soort) };
                let tekst = format!("{}{h}{s}", m.naam);
                let dx = if stip_modus { 6.0 } else { straal + 4.0 };
                let pos = p + egui::vec2(dx, -7.0);
                let g = painter.layout_no_wrap(tekst, egui::FontId::proportional(11.0), Color32::WHITE);
                painter.rect_filled(egui::Rect::from_min_size(pos, g.size()).expand(2.0), 3.0, Color32::from_black_alpha(185));
                painter.galley(pos, g, Color32::WHITE);
            }
            if hover && !m.notitie.is_empty() {
                response.clone().on_hover_text_at_pointer(format!("{}\n{}", m.naam, m.notitie));
            }
        }
    }
}

impl Plugin for Helis {
    fn run(self: Box<Self>, ui: &mut egui::Ui, _: &egui::Response, projector: &Projector, _: &MapMemory) {
        let painter = ui.painter();
        let kleur = Color32::from_rgb(120, 200, 255);
        for h in &self.lijst {
            let p = projector.project(lon_lat(h.lon, h.lat)).to_pos2();
            if let Some(k) = h.koers {
                let a = (k as f32).to_radians();
                painter.line_segment([p, p + egui::vec2(a.sin(), -a.cos()) * 22.0], egui::Stroke::new(2.0, kleur));
            }
            let r = 7.0;
            let ruit = vec![p + egui::vec2(0.0, -r), p + egui::vec2(r, 0.0), p + egui::vec2(0.0, r), p + egui::vec2(-r, 0.0)];
            painter.add(egui::Shape::convex_polygon(ruit, kleur, egui::Stroke::new(1.5, Color32::BLACK)));
            let hoogte = h.hoogte_ft.map(|f| format!(" · {} m", (f * 0.3048).round())).unwrap_or_default();
            let tekst = format!("🚁 {}{hoogte}", h.naam());
            let pos = p + egui::vec2(10.0, 4.0);
            let galley = painter.layout_no_wrap(tekst, egui::FontId::proportional(12.0), kleur);
            painter.rect_filled(egui::Rect::from_min_size(pos, galley.size()).expand(2.0), 3.0, Color32::from_black_alpha(170));
            painter.galley(pos, galley, kleur);
        }
    }
}

/// Afstand in km tussen twee punten (haversine).
fn km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (f1, f2) = (lat1.to_radians(), lat2.to_radians());
    let (df, dl) = ((lat2 - lat1).to_radians(), (lon2 - lon1).to_radians());
    let a = (df / 2.0).sin().powi(2) + f1.cos() * f2.cos() * (dl / 2.0).sin().powi(2);
    12_742.0 * a.sqrt().asin()
}

/// Kleur voor de warmtekaart: doorzichtig → blauw → groen → geel → rood, met oplopende dekking.
fn warmte_kleur(t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.0 {
        return Color32::TRANSPARENT;
    }
    // Vijf stops voor een vloeiende regenboog-achtige ramp.
    let stops = [
        (0.0f32, (40u8, 70, 200)),   // blauw (laag)
        (0.30, (40, 180, 120)),      // groen
        (0.55, (230, 220, 40)),      // geel
        (0.78, (240, 140, 20)),      // oranje
        (1.0, (220, 30, 30)),        // rood (hoog)
    ];
    let mut kleur = stops[stops.len() - 1].1;
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let u = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
            kleur = (
                (c0.0 as f32 + (c1.0 as f32 - c0.0 as f32) * u) as u8,
                (c0.1 as f32 + (c1.1 as f32 - c0.1 as f32) * u) as u8,
                (c0.2 as f32 + (c1.2 as f32 - c0.2 as f32) * u) as u8,
            );
            break;
        }
    }
    // Alpha snel oplopend vanaf nul, zodat randen zacht uitvloeien.
    let a = (t.sqrt() * 205.0).clamp(0.0, 205.0) as u8;
    Color32::from_rgba_unmultiplied(kleur.0, kleur.1, kleur.2, a)
}

/// Warmtekaart: dichtheid van meldingen als vloeiende waas. We bouwen een laag-resolutie intensiteitsbeeld
/// (gaussian-gespreid) en laten de GPU dat met lineaire interpolatie uitvergroten → zachte, ronde blobs.
struct Warmtekaart<'a> {
    punten: Vec<Position>,
    tex: &'a mut Option<egui::TextureHandle>,
}

impl Plugin for Warmtekaart<'_> {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, _: &MapMemory) {
        let rect = response.rect;
        let schaal = 8.0_f32; // 1 textuurpixel = 8 schermpixels; lin+upscaling maakt het glad
        let w = (rect.width() / schaal).ceil() as usize;
        let h = (rect.height() / schaal).ceil() as usize;
        if w < 2 || h < 2 {
            return;
        }
        // Gaussian-kernel (straal 5 textuurpixels ≈ 40 px blob-straal) voor zachte overgangen.
        const R: isize = 5;
        let sig2 = 2.0 * 2.6_f32 * 2.6;
        let mut kern = [[0f32; (2 * R + 1) as usize]; (2 * R + 1) as usize];
        for dy in -R..=R {
            for dx in -R..=R {
                kern[(dy + R) as usize][(dx + R) as usize] = (-((dx * dx + dy * dy) as f32) / sig2).exp();
            }
        }
        let mut veld = vec![0f32; w * h];
        for pos in &self.punten {
            let p = projector.project(*pos).to_pos2();
            if !rect.contains(p) {
                continue;
            }
            let cx = ((p.x - rect.left()) / schaal) as isize;
            let cy = ((p.y - rect.top()) / schaal) as isize;
            for dy in -R..=R {
                for dx in -R..=R {
                    let (x, y) = (cx + dx, cy + dy);
                    if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
                        veld[y as usize * w + x as usize] += kern[(dy + R) as usize][(dx + R) as usize];
                    }
                }
            }
        }
        let max = veld.iter().copied().fold(0.0f32, f32::max);
        if max <= 0.0 {
            return;
        }
        let pixels: Vec<Color32> = veld.iter().map(|&v| warmte_kleur((v / max).powf(0.55))).collect();
        let beeld = egui::ColorImage { size: [w, h], pixels, source_size: egui::vec2(w as f32, h as f32) };
        let tex = ui.ctx().load_texture("warmtekaart", beeld, egui::TextureOptions::LINEAR);
        ui.painter().image(
            tex.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        *self.tex = Some(tex); // levend houden tot het frame getekend is
    }
}

/// Legenda: kleuren per discipline, gloed en clusters, en het icoon van elke soort.
fn legenda(ui: &mut egui::Ui) {
    ui.set_max_width(440.0);
    ui.horizontal_wrapped(|ui| {
        for d in ["ambulance", "brandweer", "politie", "knrm", "onbekend"] {
            crate::iconen::klein(ui, None, discipline_kleur(d), 14.0);
            ui.label(RichText::new(d).small());
        }
    });
    ui.label(RichText::new("Gloed: minder dan 15 minuten oud (vervaagt). Cijfer: meldingen dicht bij elkaar (klik om in te zoomen); \
        de ring toont de verdeling over de disciplines.").small().weak());
    let grijs = Color32::from_gray(90);
    egui::ScrollArea::vertical().max_height(260.0).id_salt("p2000-legenda").show(ui, |ui| {
        egui::Grid::new("p2000-legenda-grid").num_columns(4).spacing([6.0, 3.0]).show(ui, |ui| {
            let mut soorten: Vec<_> = p2000_model::incident::soorten().collect();
            soorten.sort_by_key(|s| s.1);
            for (k, (code, naam)) in soorten.into_iter().enumerate() {
                crate::iconen::klein(ui, Some(code), grijs, 16.0);
                ui.label(RichText::new(naam).small());
                if k % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    });
}

/// Kaartpunt voor een melding: kleur van de discipline, icoon van de soort, gloed als hij minder dan 15 minuten oud is.
fn kaartpunt(m: &Melding, pos: Position, sel: bool) -> Punt {
    let vers = leeftijd_s(&m.tijd).map_or(0.0, |s| (1.0 - s as f32 / 900.0).clamp(0.0, 1.0));
    let soort = m.incident.as_deref();
    let naam = soort.map(p2000_model::incident::soort_naam).filter(|n| !n.is_empty()).unwrap_or(&m.discipline);
    let mut tekst: String = m.tekst.chars().take(70).collect();
    if m.tekst.chars().count() > 70 {
        tekst.push('…');
    }
    Punt {
        pos,
        kleur: discipline_kleur(&m.discipline),
        icoon: crate::iconen::voor(soort),
        id: m.id.clone(),
        sel,
        vers,
        dekking: 1.0,
        label: format!("{} · {} — {tekst}", tijd_kort(&m.tijd), naam),
    }
}

/// Eén melding op de kaart.
struct Punt {
    pos: Position,
    kleur: Color32,
    icoon: usize,
    id: String,
    sel: bool,
    /// 0..1: hoe vers (gloed), 0 = ouder dan een kwartier.
    vers: f32,
    /// 0..1: dekking (replay).
    dekking: f32,
    /// Tooltip.
    label: String,
}

/// Wat er op de kaart is aangeklikt.
enum KaartKlik {
    Melding(String),
    /// Cluster: inzoomen op dit midden.
    Cluster(Position),
}

/// Markers op de kaart: pins met een icoon per soort; dicht op elkaar (uitgezoomd) worden het clusters met het aantal
/// en een ring per discipline. Vanaf `ZOOM_LOS` geen clusters meer; pins op dezelfde plek (woonplaatscentrum) waaieren
/// dan uit.
struct Markers<'a> {
    punten: Vec<Punt>,
    klik: &'a mut Option<KaartKlik>,
}

const ZOOM_LOS: f64 = 13.0;
const CLUSTER_PX: f32 = 38.0;

impl Plugin for Markers<'_> {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, memory: &MapMemory) {
        let tex = crate::iconen::textuur(ui.ctx());
        let painter = ui.painter().with_clip_rect(response.rect);
        let muis = response.hover_pos();
        // Schermposities; geselecteerde los en als laatste (bovenop)
        let mut punten: Vec<(Pos2, &Punt)> = self.punten.iter().map(|p| (projector.project(p.pos).to_pos2(), p)).collect();
        punten.sort_by_key(|p| p.1.sel);
        let mut losse: Vec<(Pos2, &Punt)> = Vec::new();
        // (midden op scherm, leden)
        let mut clusters: Vec<(Pos2, Vec<(Pos2, &Punt)>)> = Vec::new();
        if memory.zoom() < ZOOM_LOS {
            for (p, m) in punten {
                if m.sel {
                    losse.push((p, m));
                    continue;
                }
                match clusters.iter_mut().find(|c| c.0.distance(p) < CLUSTER_PX) {
                    Some(c) => {
                        c.1.push((p, m));
                        let n = c.1.len() as f32;
                        c.0 = c.0 + (p - c.0) / n;
                    }
                    None => clusters.push((p, vec![(p, m)])),
                }
            }
            for c in clusters.iter_mut().filter(|c| c.1.len() == 1) {
                losse.push(c.1[0]);
                c.1.clear();
            }
            clusters.retain(|c| !c.1.is_empty());
        } else {
            // Uitwaaieren: pins op (bijna) dezelfde plek in een kring
            let mut groepen: Vec<(Pos2, Vec<&Punt>)> = Vec::new();
            for (p, m) in punten {
                match groepen.iter_mut().find(|g| g.0.distance(p) < 3.0) {
                    Some(g) => g.1.push(m),
                    None => groepen.push((p, vec![m])),
                }
            }
            for (p, leden) in groepen {
                let n = leden.len();
                let straal = if n > 1 { 14.0 + 2.5 * n as f32 } else { 0.0 };
                if n > 1 {
                    painter.circle_stroke(p, straal, Stroke::new(1.0, Color32::from_white_alpha(90)));
                }
                for (k, m) in leden.into_iter().enumerate() {
                    let a = std::f32::consts::TAU * k as f32 / n as f32 - std::f32::consts::FRAC_PI_2;
                    let q = p + egui::vec2(a.cos(), a.sin()) * straal;
                    if n > 1 {
                        painter.line_segment([p, q], Stroke::new(1.0, Color32::from_white_alpha(90)));
                    }
                    losse.push((q, m));
                }
            }
            losse.sort_by_key(|p| p.1.sel);
        }
        let mut beste: Option<(f32, usize)> = None; // index: clusters eerst, dan losse
        let mut vers_aan = false;
        for (i, (c, leden)) in clusters.iter().enumerate() {
            let mut aandelen: Vec<(Color32, usize)> = Vec::new();
            for (_, m) in leden {
                match aandelen.iter_mut().find(|a| a.0 == m.kleur) {
                    Some(a) => a.1 += 1,
                    None => aandelen.push((m.kleur, 1)),
                }
            }
            aandelen.sort_by_key(|a| std::cmp::Reverse(a.1));
            let vers = leden.iter().map(|m| m.1.vers).fold(0.0, f32::max);
            vers_aan |= vers > 0.0;
            crate::iconen::cluster(&painter, *c, &aandelen, vers);
            if let Some(d) = muis.map(|m| m.distance(*c)) {
                if d < 20.0 && beste.is_none_or(|(bd, _)| d < bd) {
                    beste = Some((d, i));
                }
            }
        }
        for (i, (p, m)) in losse.iter().enumerate() {
            vers_aan |= m.vers > 0.0;
            let pin = crate::iconen::Pin { kleur: m.kleur, icoon: m.icoon, vers: m.vers, geselecteerd: m.sel, dekking: m.dekking };
            crate::iconen::pin(&painter, &tex, *p, &pin);
            if let Some(d) = muis.map(|mu| mu.distance(crate::iconen::kop(*p, m.sel))) {
                if d < crate::iconen::straal(m.sel) + 3.0 && beste.is_none_or(|(bd, _)| d < bd) {
                    beste = Some((d, clusters.len() + i));
                }
            }
        }
        if vers_aan {
            // Gloed neemt af met de leeftijd: af en toe opnieuw tekenen is genoeg
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(30));
        }
        let Some((_, i)) = beste else { return };
        if i < clusters.len() {
            let leden = &clusters[i].1;
            let mut tekst = format!("{} meldingen — klik om in te zoomen", leden.len());
            for (_, m) in leden.iter().take(6) {
                tekst.push_str(&format!("\n{}", m.label));
            }
            response.clone().on_hover_text_at_pointer(tekst);
            if response.clicked() {
                let n = leden.len() as f64;
                let (lat, lon) = leden.iter().fold((0.0, 0.0), |a, (_, m)| (a.0 + m.pos.y() / n, a.1 + m.pos.x() / n));
                *self.klik = Some(KaartKlik::Cluster(lon_lat(lon, lat)));
            }
        } else {
            let m = losse[i - clusters.len()].1;
            response.clone().on_hover_text_at_pointer(&m.label);
            if response.clicked() {
                *self.klik = Some(KaartKlik::Melding(m.id.clone()));
            }
        }
    }
}

impl App {
    /// Linker navigatiezijbalk in SkirmTAK-stijl (op brede schermen): gegroepeerde tabs met eigen vectoriconen,
    /// inklapbaar naar een smalle 52 px iconenbalk.
    fn nav_zijbalk(&mut self, ui: &mut egui::Ui) {
        let p = crate::stijl::Palet::van(ui);
        let tex = crate::iconen::textuur(ui.ctx());
        let compact = self.nav_compact;
        const GROEPEN: &[(&str, &[(Tab, &str, &str)])] = &[
            (
                "Actueel",
                &[
                    (Tab::Live, "nav-meldingen", "Meldingen"),
                    (Tab::Lopend, "nav-lopend", "Nu bezig"),
                    (Tab::Kaart, "nav-kaart", "Kaart"),
                ],
            ),
            (
                "Analyse",
                &[
                    (Tab::Tabel, "nav-tabel", "Tabel"),
                    (Tab::Builder, "nav-query", "Query Builder"),
                    (Tab::Statistiek, "nav-stats", "Statistiek"),
                ],
            ),
            ("Systeem", &[(Tab::Api, "nav-api", "API")]),
        ];
        egui::Panel::left("nav")
            .exact_size(if compact { 52.0 } else { 196.0 })
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(p.chrome)
                    .stroke(egui::Stroke::new(1.0, p.rand))
                    .inner_margin(egui::Margin::symmetric(if compact { 6 } else { 10 }, 8)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical().id_salt("p2000-nav-scroll").show(ui, |ui| {
                    for (titel, tabs) in GROEPEN {
                        if !compact {
                            crate::stijl::sectie_kop(ui, titel);
                        } else {
                            ui.add_space(6.0);
                        }
                        for &(tab, icoon_naam, naam) in *tabs {
                            let actief = match self.weergave {
                                Weergave::Tabbladen => self.tab == tab,
                                Weergave::Vensters => self.vensters.contains(&tab),
                            };
                            let fg = if actief { p.accent } else { p.tekst };
                            let bg = if actief { p.accent_bg } else { Color32::TRANSPARENT };
                            let rand = if actief { Stroke::new(1.0, p.accent) } else { Stroke::NONE };
                            let idx = crate::iconen::index(icoon_naam);
                            let knop_h = if compact { 32.0 } else { 29.0 };
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), knop_h), egui::Sense::click());
                            let hover_bg = if resp.hovered() && !actief { p.vlak2 } else { bg };
                            ui.painter().rect(rect, 6.0, hover_bg, rand, egui::StrokeKind::Inside);
                            if compact {
                                crate::iconen::teken(ui.painter(), &tex, idx, egui::Rect::from_center_size(rect.center(), egui::vec2(18.0, 18.0)), fg);
                            } else {
                                let ir = egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0, rect.center().y), egui::vec2(15.0, 15.0));
                                crate::iconen::teken(ui.painter(), &tex, idx, ir, fg);
                                let tekst = if tab == Tab::Lopend && !self.lopend.is_empty() {
                                    format!("{naam} ({})", self.lopend.len())
                                } else {
                                    naam.to_string()
                                };
                                ui.painter().text(
                                    egui::pos2(rect.left() + 30.0, rect.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    tekst,
                                    egui::FontId::proportional(13.0),
                                    fg,
                                );
                            }
                            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(naam).clicked() {
                                match self.weergave {
                                    Weergave::Tabbladen => self.tab = tab,
                                    Weergave::Vensters => {
                                        if self.vensters.contains(&tab) {
                                            self.vensters.retain(|v| *v != tab);
                                        } else {
                                            self.vensters.push(tab);
                                        }
                                    }
                                }
                            }
                            ui.add_space(2.0);
                        }
                    }
                    if !compact {
                        crate::stijl::sectie_kop(ui, "Weergave");
                        let (andere, label) = match self.weergave {
                            Weergave::Tabbladen => (Weergave::Vensters, "Vensters"),
                            Weergave::Vensters => (Weergave::Tabbladen, "Tabbladen"),
                        };
                        if ui.add(egui::Button::new(label).min_size(egui::vec2(ui.available_width(), 26.0))).clicked() {
                            self.weergave = andere;
                        }
                        if ui.add(egui::Button::new("Wallboard").min_size(egui::vec2(ui.available_width(), 26.0))).clicked() {
                            self.wallboard = true;
                        }
                    }
                });
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    ui.add_space(2.0);
                    if compact {
                        if ui.add(egui::Button::new("»").min_size(egui::vec2(ui.available_width(), 26.0))).on_hover_text("Navigatie uitklappen").clicked() {
                            self.nav_compact = false;
                        }
                    } else {
                        ui.label(RichText::new(format!("versie {}", env!("P2000_VERSIE"))).monospace().size(9.5).color(p.zacht));
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (val, icoon_naam, tip) in [
                                (crate::stijl::ThemaModus::Donker, "thema-donker", "Meldkamer-donker"),
                                (crate::stijl::ThemaModus::Licht, "thema-licht", "Daglicht"),
                                (crate::stijl::ThemaModus::Zachtgrijs, "thema-grijs", "Zachtgrijs"),
                                (crate::stijl::ThemaModus::Systeem, "thema-systeem", "Volg systeemthema"),
                            ] {
                                let actief = self.thema_modus == val;
                                let (rect, resp) = ui.allocate_exact_size(egui::vec2(26.0, 24.0), egui::Sense::click());
                                let bg = if actief { p.accent_bg } else if resp.hovered() { p.vlak2 } else { Color32::TRANSPARENT };
                                let rand = if actief { Stroke::new(1.0, p.accent) } else { Stroke::NONE };
                                ui.painter().rect(rect, 5.0, bg, rand, egui::StrokeKind::Inside);
                                crate::iconen::teken(
                                    ui.painter(),
                                    &tex,
                                    crate::iconen::index(icoon_naam),
                                    egui::Rect::from_center_size(rect.center(), egui::vec2(14.0, 14.0)),
                                    if actief { p.accent } else { p.zacht },
                                );
                                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
                                    self.thema_modus = val;
                                    crate::stijl::pas_thema_toe(ui.ctx(), val);
                                }
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("«").on_hover_text("Navigatie inklappen").clicked() {
                                    self.nav_compact = true;
                                }
                            });
                        });
                    }
                });
            });
    }

    fn kopbalk(&mut self, ui: &mut egui::Ui) {
        if crate::stijl::smal(ui.ctx()) {
            self.kopbalk_mobiel(ui);
        } else {
            self.kopbalk_desktop(ui);
        }
    }

    /// Compacte 1-regelige kopbalk voor telefoon/mobiel: titel + live-status links, filter/push/thema rechts.
    fn kopbalk_mobiel(&mut self, ui: &mut egui::Ui) {
        let p = crate::stijl::Palet::van(ui);
        let tex = crate::iconen::textuur(ui.ctx());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("P2000").size(17.0).strong().color(p.tekst));
            let (ws_kleur, ws_tekst) = match &self.ws {
                Verbinding::Open(..) => (p.groen, "live"),
                Verbinding::Bezig(..) => (p.geel, "…"),
                Verbinding::Weg(..) => (p.rood, "offline"),
            };
            stip(ui, ws_kleur);
            ui.label(RichText::new(ws_tekst).size(12.0).color(p.zacht));

            // Compacte ontvanger-pil (bijv. "3/3"): tik opent Meer-sheet met details per ontvanger.
            if !self.nodes.is_empty() {
                let totaal = self.nodes.len();
                let online = self
                    .nodes
                    .values()
                    .filter(|n| n.serial_connected && leeftijd_s(&n.updated_at).is_some_and(|s| s < NODE_TIMEOUT_S))
                    .count();
                let pil_fg = if online == totaal { p.groen } else if online > 0 { p.geel } else { p.rood };
                let pil_bg = if self.meer_venster { p.accent_bg } else { p.vlak2 };
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(38.0, 24.0), egui::Sense::click());
                ui.painter().rect(rect, 12.0, pil_bg, Stroke::new(1.0, p.rand), egui::StrokeKind::Inside);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{online}/{totaal}"),
                    egui::FontId::proportional(11.0),
                    pil_fg,
                );
                if resp.on_hover_text("Ontvangers & status").clicked() {
                    self.meer_venster = !self.meer_venster;
                    if self.meer_venster {
                        self.filters_venster = false;
                        self.push_venster = false;
                    }
                }
            }

            // Rechter acties: thema-icoon, (op Android) push-bel, filterknop met badge.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (volgende, icoon_naam, uitleg) = match self.thema_modus {
                    crate::stijl::ThemaModus::Systeem => (crate::stijl::ThemaModus::Licht, "thema-systeem", "Thema: systeem"),
                    crate::stijl::ThemaModus::Licht => (crate::stijl::ThemaModus::Donker, "thema-licht", "Thema: licht"),
                    crate::stijl::ThemaModus::Donker => (crate::stijl::ThemaModus::Zachtgrijs, "thema-donker", "Thema: donker"),
                    crate::stijl::ThemaModus::Zachtgrijs => (crate::stijl::ThemaModus::Systeem, "thema-grijs", "Thema: grijs"),
                };
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 28.0), egui::Sense::click());
                ui.painter().rect(rect, 7.0, p.vlak2, Stroke::new(1.0, p.rand), egui::StrokeKind::Inside);
                crate::iconen::teken(
                    ui.painter(),
                    &tex,
                    crate::iconen::index(icoon_naam),
                    egui::Rect::from_center_size(rect.center(), egui::vec2(15.0, 15.0)),
                    p.tekst,
                );
                if resp.on_hover_text(uitleg).clicked() {
                    self.thema_modus = volgende;
                    crate::stijl::pas_thema_toe(ui.ctx(), volgende);
                }

                #[cfg(any(target_os = "android", target_arch = "wasm32"))]
                {
                    #[cfg(target_os = "android")]
                    let (open, dot) = {
                        let heeft_token = android_files_dir()
                            .and_then(|d| std::fs::read_to_string(d.join("fcm_token.txt")).ok())
                            .is_some_and(|s| !s.trim().is_empty());
                        (self.push_venster, if heeft_token { Some(p.groen) } else { Some(p.geel) })
                    };
                    #[cfg(target_arch = "wasm32")]
                    let (open, dot) = (js_push_open(), if js_push_actief() { Some(p.groen) } else { None });

                    let bg = if open { p.accent_bg } else { p.vlak2 };
                    let rand = if open { p.accent } else { p.rand };
                    let fg = if open { p.accent } else { p.tekst };
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 28.0), egui::Sense::click());
                    ui.painter().rect(rect, 7.0, bg, Stroke::new(1.0, rand), egui::StrokeKind::Inside);
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "🔔",
                        egui::FontId::proportional(14.0),
                        fg,
                    );
                    if let Some(dk) = dot {
                        ui.painter().circle_filled(egui::pos2(rect.right() - 5.0, rect.top() + 5.0), 3.0, dk);
                    }
                    if resp.on_hover_text("Pushmeldingen").clicked() {
                        #[cfg(target_os = "android")]
                        {
                            self.push_venster = !self.push_venster;
                            if self.push_venster {
                                self.filters_venster = false;
                                self.meer_venster = false;
                            }
                        }
                        #[cfg(target_arch = "wasm32")]
                        {
                            self.filters_venster = false;
                            self.meer_venster = false;
                            js_toggle_push();
                        }
                    }
                }

                if self.weergave == Weergave::Tabbladen && matches!(self.tab, Tab::Live | Tab::Kaart | Tab::Tabel) {
                    let n_actief = self.filter.aantal_actief();
                    let actief = self.filters_venster || n_actief > 0;
                    let label = if n_actief > 0 { format!("Filters ({n_actief})") } else { "Filters".to_string() };
                    let knop_b = if n_actief > 0 { 92.0 } else { 74.0 };
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(knop_b, 28.0), egui::Sense::click());
                    let bg = if self.filters_venster || n_actief > 0 { p.accent_bg } else { p.vlak2 };
                    let rand = if actief { Stroke::new(1.0, p.accent) } else { Stroke::new(1.0, p.rand) };
                    let fg = if actief { p.accent } else { p.tekst };
                    ui.painter().rect(rect, 7.0, bg, rand, egui::StrokeKind::Inside);
                    crate::iconen::teken(
                        ui.painter(),
                        &tex,
                        crate::iconen::index("ui-filter"),
                        egui::Rect::from_center_size(egui::pos2(rect.left() + 13.0, rect.center().y), egui::vec2(14.0, 14.0)),
                        fg,
                    );
                    ui.painter().text(
                        egui::pos2(rect.left() + 25.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        egui::FontId::proportional(12.5),
                        fg,
                    );
                    if resp.on_hover_text("Filters openen").clicked() {
                        self.filters_venster = !self.filters_venster;
                        if self.filters_venster {
                            self.push_venster = false;
                            self.meer_venster = false;
                            #[cfg(target_arch = "wasm32")]
                            js_sluit_push();
                        }
                    }
                }
            });
        });
    }

    /// Volledige kopbalk voor brede schermen (tablet/desktop).
    fn kopbalk_desktop(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.heading(RichText::new("P2000").strong());
            let (kleur, tekst) = match &self.ws {
                Verbinding::Open(..) => (Color32::from_rgb(60, 200, 90), "live".to_string()),
                Verbinding::Bezig(..) => (Color32::from_rgb(235, 170, 30), "verbinden…".to_string()),
                Verbinding::Weg(_, e) => (Color32::from_rgb(220, 50, 50), format!("offline ({e})")),
            };
            stip(ui, kleur).on_hover_text("WebSocket /api/live");
            ui.label(tekst);
            ui.separator();
            ui.label(RichText::new(TABS.iter().find(|t| t.0 == self.tab).map_or("", |t| t.1)).strong());
            if self.weergave == Weergave::Tabbladen && matches!(self.tab, Tab::Live | Tab::Kaart | Tab::Tabel) {
                ui.separator();
                let p = crate::stijl::Palet::van(ui);
                let n_actief = self.filter.aantal_actief();
                let actief = !self.filters_dicht || n_actief > 0;
                let label = if n_actief > 0 { format!("Filters ({n_actief})") } else { "Filters".to_string() };
                let knop_b = if n_actief > 0 { 92.0 } else { 74.0 };
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(knop_b, 24.0), egui::Sense::click());
                let bg = if actief { p.accent_bg } else if resp.hovered() { p.vlak2 } else { Color32::TRANSPARENT };
                let rand = if actief { Stroke::new(1.0, p.accent) } else { Stroke::new(1.0, p.rand) };
                let fg = if actief { p.accent } else { p.tekst };
                ui.painter().rect(rect, 6.0, bg, rand, egui::StrokeKind::Inside);
                let tex = crate::iconen::textuur(ui.ctx());
                crate::iconen::teken(
                    ui.painter(),
                    &tex,
                    crate::iconen::index("ui-filter"),
                    egui::Rect::from_center_size(egui::pos2(rect.left() + 13.0, rect.center().y), egui::vec2(14.0, 14.0)),
                    fg,
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 25.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    label,
                    egui::FontId::proportional(12.5),
                    fg,
                );
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("filterzijbalk tonen/verbergen").clicked() {
                    self.filters_dicht = !self.filters_dicht;
                }
            }
            #[cfg(target_os = "android")]
            {
                ui.separator();
                ui.toggle_value(&mut self.push_venster, "🔔 Push").on_hover_text("Welke meldingen een telefoonmelding geven");
            }
            #[cfg(target_arch = "wasm32")]
            {
                ui.separator();
                let p = crate::stijl::Palet::van(ui);
                let open = js_push_open();
                let aan = js_push_actief();
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(66.0, 24.0), egui::Sense::click());
                let bg = if open { p.accent_bg } else if resp.hovered() { p.vlak2 } else { Color32::TRANSPARENT };
                let rand = if open { Stroke::new(1.0, p.accent) } else { Stroke::new(1.0, p.rand) };
                let fg = if open { p.accent } else { p.tekst };
                ui.painter().rect(rect, 6.0, bg, rand, egui::StrokeKind::Inside);
                ui.painter().text(
                    egui::pos2(rect.left() + 12.0, rect.center().y),
                    egui::Align2::CENTER_CENTER,
                    "🔔",
                    egui::FontId::proportional(12.5),
                    fg,
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 23.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Push",
                    egui::FontId::proportional(12.5),
                    fg,
                );
                if aan {
                    ui.painter().circle_filled(egui::pos2(rect.right() - 6.0, rect.top() + 5.0), 3.0, p.groen);
                }
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Pushmeldingen in de browser").clicked() {
                    js_toggle_push();
                }
            }
            ui.separator();
            for n in self.nodes.values() {
                let online = n.serial_connected && leeftijd_s(&n.updated_at).is_some_and(|s| s < NODE_TIMEOUT_S);
                let kleur = if online { Color32::from_rgb(60, 200, 90) } else { Color32::from_rgb(220, 50, 50) };
                let mut info = format!("laatste status {}\n{} berichten sinds start", tijd_kort(&n.updated_at), n.messages_total);
                if let Some(r) = n.rssi {
                    info += &format!("\nRSSI {r:.1} dBm");
                }
                if let Some(v) = n.vbat {
                    info += &format!("\naccu decoder {v:.2} V");
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    stip(ui, kleur);
                    ui.label(RichText::new(&n.node).color(leesbaar(ui, kleur)));
                })
                .response
                .on_hover_text(info);
            }
        });
    }

    /// Duim-vriendelijke onderbalk op mobiel (5 grote knoppen: Meldingen, Nu bezig, Kaart, Statistiek, Meer).
    /// Geeft de bovenkant van de balk terug (voor het positioneren van mobiele sheets).
    fn nav_onderbalk(&mut self, ui: &mut egui::Ui) -> f32 {
        let p = crate::stijl::Palet::van(ui);
        let tex = crate::iconen::textuur(ui.ctx());
        let onder_marge: i8 = if cfg!(target_os = "android") { 18 } else { 6 };
        let resp = egui::Panel::bottom("mobiel_nav")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(p.chrome)
                    .stroke(Stroke::new(1.0, p.rand))
                    .inner_margin(egui::Margin { left: 4, right: 4, top: 6, bottom: onder_marge }),
            )
            .show(ui, |ui| {
                let totaal_b = ui.available_width();
                let item_b = (totaal_b / 5.0).max(52.0);
                let meer_tab = matches!(self.tab, Tab::Tabel | Tab::Builder | Tab::Api);
                let lopend_n = self.lopend.len();

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (idx_pos, (opt_tab, icoon, naam)) in [
                        (Some(Tab::Live), Some("nav-meldingen"), "Meldingen"),
                        (Some(Tab::Lopend), Some("nav-lopend"), "Nu bezig"),
                        (Some(Tab::Kaart), Some("nav-kaart"), "Kaart"),
                        (Some(Tab::Statistiek), Some("nav-stats"), "Statistiek"),
                        (None, None, "Meer"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let actief = match opt_tab {
                            Some(t) => !self.meer_venster && self.tab == t,
                            None => self.meer_venster || meer_tab,
                        };
                        let fg = if actief { p.accent } else { p.zacht };
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(item_b, 48.0), egui::Sense::click());
                        let pil = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.top() + 15.0), egui::vec2(46.0, 26.0));
                        if actief {
                            ui.painter().rect(pil, 13.0, p.accent_bg, Stroke::new(1.0, p.accent), egui::StrokeKind::Inside);
                        } else if r.hovered() {
                            ui.painter().rect_filled(pil, 13.0, p.vlak2);
                        }
                        if let Some(icoon_naam) = icoon {
                            crate::iconen::teken(
                                ui.painter(),
                                &tex,
                                crate::iconen::index(icoon_naam),
                                egui::Rect::from_center_size(pil.center(), egui::vec2(17.0, 17.0)),
                                fg,
                            );
                        } else {
                            // Drie strakke stippen voor "Meer"
                            for dx in [-6.0f32, 0.0, 6.0] {
                                ui.painter().circle_filled(pil.center() + egui::vec2(dx, 0.0), 2.1, fg);
                            }
                        }
                        // Live tellerbadge op "Nu bezig"
                        if idx_pos == 1 && lopend_n > 0 {
                            let c = egui::pos2(pil.right() - 6.0, pil.top() + 5.0);
                            ui.painter().circle_filled(c, 7.5, p.rood);
                            ui.painter().text(
                                c,
                                egui::Align2::CENTER_CENTER,
                                if lopend_n > 9 { "9+".to_string() } else { lopend_n.to_string() },
                                egui::FontId::proportional(9.5),
                                Color32::WHITE,
                            );
                        }
                        ui.painter().text(
                            egui::pos2(rect.center().x, rect.bottom() - 8.0),
                            egui::Align2::CENTER_CENTER,
                            naam,
                            egui::FontId::proportional(if actief { 10.5 } else { 10.0 }),
                            fg,
                        );
                        if r.clicked() {
                            #[cfg(target_arch = "wasm32")]
                            js_sluit_push();
                            match opt_tab {
                                Some(t) => {
                                    self.weergave = Weergave::Tabbladen;
                                    self.tab = t;
                                    self.meer_venster = false;
                                    self.filters_venster = false;
                                    self.push_venster = false;
                                }
                                None => {
                                    self.meer_venster = !self.meer_venster;
                                    if self.meer_venster {
                                        self.filters_venster = false;
                                        self.push_venster = false;
                                    }
                                }
                            }
                        }
                    }
                });
            });
        resp.response.rect.top()
    }

    /// Inhoud van het mobiele "Meer"-sheet: extra onderdelen, ontvangerstatus en thema.
    fn meer_inhoud(&mut self, ui: &mut egui::Ui) {
        let p = crate::stijl::Palet::van(ui);
        let tex = crate::iconen::textuur(ui.ctx());
        let breedte = ui.available_width();
        let tegel_b = ((breedte - 8.0) / 2.0).max(120.0);

        ui.label(RichText::new("ONDERDELEN").size(10.5).strong().color(p.zacht));
        ui.add_space(4.0);
        egui::Grid::new("meer_onderdelen").num_columns(2).spacing([8.0, 8.0]).show(ui, |ui| {
            for (i, (opt_tab, icoon, titel, sub)) in [
                (Some(Tab::Tabel), "nav-tabel", "Tabel", "Live kolommen & WHERE"),
                (Some(Tab::Builder), "nav-query", "Query Builder", "Eigen zoekvragen"),
                (Some(Tab::Api), "nav-api", "API", "REST, WS & voorbeelden"),
                (None, "nav-lopend", "Wallboard", "Schermvullende weergave"),
            ]
            .into_iter()
            .enumerate()
            {
                let actief = opt_tab.is_some_and(|t| self.tab == t);
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(tegel_b, 54.0), egui::Sense::click());
                let bg = if actief { p.accent_bg } else { p.vlak2 };
                let rand = if actief { Stroke::new(1.0, p.accent) } else { Stroke::new(1.0, p.rand) };
                let fg = if actief { p.accent } else { p.tekst };
                ui.painter().rect(rect, 10.0, bg, rand, egui::StrokeKind::Inside);
                crate::iconen::teken(
                    ui.painter(),
                    &tex,
                    crate::iconen::index(icoon),
                    egui::Rect::from_center_size(egui::pos2(rect.left() + 20.0, rect.center().y), egui::vec2(18.0, 18.0)),
                    fg,
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 36.0, rect.top() + 18.0),
                    egui::Align2::LEFT_CENTER,
                    titel,
                    egui::FontId::proportional(13.5),
                    fg,
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 36.0, rect.top() + 36.0),
                    egui::Align2::LEFT_CENTER,
                    sub,
                    egui::FontId::proportional(10.5),
                    p.zacht,
                );
                if resp.clicked() {
                    if let Some(t) = opt_tab {
                        self.weergave = Weergave::Tabbladen;
                        self.tab = t;
                    } else {
                        self.wallboard = true;
                    }
                    self.meer_venster = false;
                }
                if i % 2 == 1 {
                    ui.end_row();
                }
            }
        });

        ui.add_space(10.0);
        ui.label(RichText::new("ONTVANGERS").size(10.5).strong().color(p.zacht));
        ui.add_space(4.0);
        if self.nodes.is_empty() {
            ui.label(RichText::new("Nog geen ontvangerstatus ontvangen.").small().weak());
        } else {
            for n in self.nodes.values() {
                let online = n.serial_connected && leeftijd_s(&n.updated_at).is_some_and(|s| s < NODE_TIMEOUT_S);
                let kleur = if online { p.groen } else { p.rood };
                egui::Frame::new()
                    .fill(p.vlak2)
                    .stroke(Stroke::new(1.0, p.rand))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            stip(ui, kleur);
                            ui.label(RichText::new(&n.node).strong().color(p.tekst));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(tijd_kort(&n.updated_at)).monospace().small().color(p.zacht));
                                ui.label(RichText::new(format!("{} ber.", n.messages_total)).small().color(p.zacht));
                                if let Some(r) = n.rssi {
                                    ui.label(RichText::new(format!("{r:.0} dBm")).small().color(p.zacht));
                                }
                            });
                        });
                    });
                ui.add_space(4.0);
            }
        }

        ui.add_space(8.0);
        ui.label(RichText::new("THEMA").size(10.5).strong().color(p.zacht));
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for (val, icoon, naam) in [
                (crate::stijl::ThemaModus::Donker, "thema-donker", "Donker"),
                (crate::stijl::ThemaModus::Licht, "thema-licht", "Licht"),
                (crate::stijl::ThemaModus::Zachtgrijs, "thema-grijs", "Grijs"),
                (crate::stijl::ThemaModus::Systeem, "thema-systeem", "Systeem"),
            ] {
                let actief = self.thema_modus == val;
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(78.0, 30.0), egui::Sense::click());
                let bg = if actief { p.accent_bg } else { p.vlak2 };
                let rand = if actief { Stroke::new(1.0, p.accent) } else { Stroke::new(1.0, p.rand) };
                let fg = if actief { p.accent } else { p.tekst };
                ui.painter().rect(rect, 7.0, bg, rand, egui::StrokeKind::Inside);
                crate::iconen::teken(
                    ui.painter(),
                    &tex,
                    crate::iconen::index(icoon),
                    egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0, rect.center().y), egui::vec2(14.0, 14.0)),
                    fg,
                );
                ui.painter().text(
                    egui::pos2(rect.left() + 26.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    naam,
                    egui::FontId::proportional(12.0),
                    fg,
                );
                if resp.clicked() {
                    self.thema_modus = val;
                    crate::stijl::pas_thema_toe(ui.ctx(), val);
                }
            }
        });
        ui.add_space(6.0);
        ui.label(RichText::new(format!("Versie {}", env!("P2000_VERSIE"))).monospace().small().color(p.zacht));
    }

    /// Snelfilter-chips boven de meldingenlijst op mobiel: in één tik P1 of een discipline kiezen.
    fn mobiel_snelfilters(&mut self, ui: &mut egui::Ui) {
        let p = crate::stijl::Palet::van(ui);
        let voor = self.filter.clone();
        egui::ScrollArea::horizontal().id_salt("mobiel_snelfilters").scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let chip = |ui: &mut egui::Ui, label: &str, actief: bool, kleur: Color32| {
                    let bg = if actief { kleur.gamma_multiply(0.28) } else { p.vlak };
                    let rand = if actief { Stroke::new(1.2, kleur) } else { Stroke::new(1.0, p.rand) };
                    let fg = if actief { leesbaar(ui, kleur) } else { p.tekst };
                    ui.add(
                        egui::Button::new(RichText::new(label).size(12.5).strong().color(fg))
                            .fill(bg)
                            .stroke(rand)
                            .corner_radius(14.0)
                            .min_size(egui::vec2(0.0, 28.0)),
                    )
                };

                let alleen_p1 = self.filter.prios.len() == 1 && self.filter.prios[0] == Prio::High;
                if chip(ui, "P1", alleen_p1, prio_kleur(Prio::High)).clicked() {
                    self.filter.prios = if alleen_p1 {
                        PRIOS.iter().map(|(pr, _)| *pr).collect()
                    } else {
                        vec![Prio::High]
                    };
                }
                for (code, kort) in [("ambulance", "Ambu"), ("brandweer", "Brand"), ("politie", "Politie")] {
                    let solo = self.filter.disciplines.len() == 1 && self.filter.disciplines[0] == code;
                    if chip(ui, kort, solo, discipline_kleur(code)).clicked() {
                        self.filter.disciplines = if solo {
                            DISCIPLINES.iter().map(|s| s.to_string()).collect()
                        } else {
                            vec![code.to_string()]
                        };
                    }
                }
                if !self.filter.regios.is_empty() {
                    let lbl = if self.filter.regios.len() == 1 {
                        format!("{} ✖", regio::naam(self.filter.regios[0]))
                    } else {
                        format!("{} regio's ✖", self.filter.regios.len())
                    };
                    if chip(ui, &lbl, true, p.accent).clicked() {
                        self.filter.regios.clear();
                    }
                }
                if !self.filter.incidenten.is_empty() {
                    let lbl = if self.filter.incidenten.len() == 1 {
                        format!("{} ✖", p2000_model::incident::soort_naam(&self.filter.incidenten[0]))
                    } else {
                        format!("{} soorten ✖", self.filter.incidenten.len())
                    };
                    if chip(ui, &lbl, true, p.accent).clicked() {
                        self.filter.incidenten.clear();
                    }
                }
                if !self.filter.zoek.trim().is_empty() {
                    let z = self.filter.zoek.trim();
                    let kort: String = z.chars().take(16).collect();
                    let lbl = if z.chars().count() > 16 { format!("\"{kort}…\" ✖") } else { format!("\"{kort}\" ✖") };
                    if chip(ui, &lbl, true, p.accent).clicked() {
                        self.filter.zoek.clear();
                    }
                }
                if self.filter != Filter::default() && chip(ui, "✖ Wis", true, p.accent).clicked() {
                    self.filter = Filter::default();
                }
            });
        });
        if self.filter != voor {
            self.herlaad(ui.ctx());
            self.replay.herladen = true;
        }
    }

    fn filters(&mut self, ui: &mut egui::Ui) {
        let voor = self.filter.clone();
        ui.add(
            egui::TextEdit::singleline(&mut self.filter.zoek)
                .id(egui::Id::unique("p2000-zoek"))
                .hint_text("zoeken… (/ of Ctrl+K)")
                .desired_width(f32::INFINITY),
        )
        .on_hover_text(ZOEK_UITLEG);
        if self.filter != Filter::default() {
            ui.add_space(3.0);
            if ui.small_button("Wis alle filters").clicked() {
                self.filter = Filter::default();
            }
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Discipline").strong());
        for d in DISCIPLINES {
            let mut aan = self.filter.disciplines.iter().any(|x| x == d);
            let tekst = RichText::new(format!("■ {d}")).color(leesbaar(ui, discipline_kleur(d)));
            if ui.checkbox(&mut aan, tekst).changed() {
                self.filter.disciplines.retain(|x| x != d);
                if aan {
                    self.filter.disciplines.push(d.to_string());
                }
            }
        }
        ui.add_space(4.0);
        ui.label(RichText::new("Prioriteit").strong());
        for (p, naam) in PRIOS {
            let mut aan = self.filter.prios.contains(&p);
            if ui.checkbox(&mut aan, RichText::new(naam).color(leesbaar(ui, prio_kleur(p)))).changed() {
                self.filter.prios.retain(|x| *x != p);
                if aan {
                    self.filter.prios.push(p);
                }
            }
        }
        ui.add_space(4.0);
        let kop = match self.filter.regios.as_slice() {
            [] => "Regio: alle".to_string(),
            [r] => format!("Regio: {}", regio::naam(*r)),
            v => format!("Regio: {} gekozen", v.len()),
        };
        egui::CollapsingHeader::new(RichText::new(kop).strong()).id_salt("regio_filter").default_open(true).show(ui, |ui| {
            if ui.small_button("alle regio's").clicked() {
                self.filter.regios.clear();
            }
            for (n, naam) in regio::alle() {
                let mut aan = self.filter.regios.contains(&n);
                if ui.checkbox(&mut aan, naam).changed() {
                    self.filter.regios.retain(|x| *x != n);
                    if aan {
                        self.filter.regios.push(n);
                        self.filter.regios.sort_unstable();
                    }
                }
            }
        });
        let kop = match self.filter.incidenten.as_slice() {
            [] => "Soort: alle".to_string(),
            [s] => format!("Soort: {}", p2000_model::incident::soort_naam(s)),
            v => format!("Soort: {} gekozen", v.len()),
        };
        egui::CollapsingHeader::new(RichText::new(kop).strong()).id_salt("soort_filter").show(ui, |ui| {
            if ui.small_button("alle soorten").clicked() {
                self.filter.incidenten.clear();
            }
            for (code, naam) in p2000_model::incident::soorten() {
                let mut aan = self.filter.incidenten.iter().any(|x| x == code);
                if ui.checkbox(&mut aan, naam).changed() {
                    self.filter.incidenten.retain(|x| x != code);
                    if aan {
                        self.filter.incidenten.push(code.to_string());
                    }
                }
            }
        });
        ui.checkbox(&mut self.filter.testen, "testoproepen tonen");
        ui.add_space(8.0);
        if ui.button("Alles tonen").clicked() {
            self.filter = Filter::default();
        }

        // --- Opgeslagen filters ---
        ui.add_space(8.0);
        ui.separator();
        ui.label(RichText::new("Opgeslagen filters").strong());
        let mut laad = None;
        let mut verwijder = None;
        for (i, (naam, _)) in self.filter_presets.iter().enumerate() {
            ui.horizontal(|ui| {
                if ui.button(naam).clicked() {
                    laad = Some(i);
                }
                if ui.small_button("✕").on_hover_text("verwijderen").clicked() {
                    verwijder = Some(i);
                }
            });
        }
        if let Some(i) = verwijder {
            self.filter_presets.remove(i);
        }
        if let Some(f) = laad.and_then(|i| self.filter_presets.get(i)).map(|(_, f)| f.clone()) {
            self.filter = f;
        }
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.preset_naam).hint_text("naam…").desired_width(110.0));
            let kan = !self.preset_naam.trim().is_empty();
            if ui.add_enabled(kan, egui::Button::new("Bewaar")).clicked() {
                let naam = self.preset_naam.trim().to_string();
                self.filter_presets.retain(|(n, _)| n != &naam);
                self.filter_presets.push((naam, self.filter.clone()));
                self.preset_naam.clear();
            }
        });

        // --- Web-extra's: in de buurt + scanner (alleen in de browser) ---
        #[cfg(target_arch = "wasm32")]
        {
            ui.add_space(8.0);
            ui.separator();
            if ui
                .checkbox(&mut self.buurt, "📍 In de buurt")
                .on_hover_text("alleen meldingen binnen een straal van je locatie")
                .changed()
                && self.buurt
            {
                self.buurt_gestart = false; // (her)start de geolocatie
            }
            if self.buurt {
                ui.add(egui::Slider::new(&mut self.buurt_straal_km, 1.0..=50.0).text("km").step_by(1.0));
                match self.mijn_positie {
                    Some((la, lo)) => {
                        ui.label(RichText::new(format!("locatie: {la:.3}, {lo:.3}")).weak());
                    }
                    None => {
                        ui.label(RichText::new("wachten op locatie… (toestaan in de browser)").weak());
                    }
                }
            }
            ui.add_space(4.0);
            ui.checkbox(&mut self.scanner, "🔊 Scanner (geluid bij nieuwe melding)");
            if self.scanner {
                ui.checkbox(&mut self.scanner_spreek, "ook hardop voorlezen");
            }
        }

        // --- RSS-feed van precies deze filters (eenvoudiger dan de Query Builder) ---
        ui.add_space(8.0);
        ui.separator();
        ui.toggle_value(&mut self.rss_tonen, "📡 RSS van deze filters")
            .on_hover_text("feedlink voor een RSS-lezer met de filters hierboven (zoeken, discipline, prio, regio, soort)");
        if self.rss_tonen {
            let q = self.filter.query(0, None, None);
            let q: Vec<&str> = q.split('&').filter(|d| !d.starts_with("limit=")).collect();
            let url = if q.is_empty() { format!("{}/api/rss", self.basis) } else { format!("{}/api/rss?{}", self.basis, q.join("&")) };
            ui.horizontal(|ui| {
                if ui.button("📋 Kopieer link").clicked() {
                    ui.ctx().copy_text(url.clone());
                }
                ui.hyperlink_to("openen", &url);
            });
            ui.add(egui::Label::new(RichText::new(&url).monospace().small().weak()).wrap());
            #[cfg(target_arch = "wasm32")]
            if self.buurt {
                ui.label(RichText::new("let op: \"in de buurt\" zit niet in de feed").small().weak());
            }
        }

        if self.filter != voor {
            self.filter_gewijzigd = Some(ui.input(|i| i.time));
        }
    }

    /// Instellingen voor de native pushmeldingen: welke meldingen een notificatie op de telefoon geven.
    fn push_instellingen(&mut self, ui: &mut egui::Ui) {
        let voor = self.push.clone();
        ui.label(
            RichText::new("Je krijgt een melding op je telefoon bij nieuwe oproepen die passen. De app hoeft niet open te staan.")
                .weak(),
        );
        #[cfg(target_os = "android")]
        {
            let heeft_token = android_files_dir()
                .and_then(|d| std::fs::read_to_string(d.join("fcm_token.txt")).ok())
                .is_some_and(|s| !s.trim().is_empty());
            ui.add_space(4.0);
            if heeft_token {
                let groen = crate::stijl::Palet::van(ui).groen;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    stip(ui, groen);
                    ui.label(RichText::new("Apparaat geregistreerd voor pushmeldingen").small().color(groen));
                });
            } else {
                ui.label(
                    RichText::new("⚠ Nog geen FCM-token ontvangen. Controleer of firebaseinstallations.googleapis.com niet door een DNS-blokkering (zoals NextDNS) wordt tegengehouden en herstart de app.")
                        .small()
                        .color(crate::stijl::Palet::van(ui).geel),
                );
            }
        }
        ui.add_space(8.0);

        ui.label(RichText::new("Disciplines").strong());
        ui.label(RichText::new("niets aangevinkt = alle disciplines").weak());
        for d in DISCIPLINES {
            let mut aan = self.push.disciplines.iter().any(|x| x == d);
            let tekst = RichText::new(format!("■ {d}")).color(leesbaar(ui, discipline_kleur(d)));
            if ui.checkbox(&mut aan, tekst).changed() {
                self.push.disciplines.retain(|x| x != d);
                if aan {
                    self.push.disciplines.push(d.to_string());
                }
            }
        }
        ui.add_space(8.0);

        ui.label(RichText::new("Vanaf prioriteit").strong());
        for (p, naam) in [(1u8, "alleen prio 1 (A1/P1)"), (2, "prio 1 en 2"), (3, "alle meldingen")] {
            ui.radio_value(&mut self.push.prio, p, naam);
        }
        ui.add_space(8.0);

        ui.label(RichText::new("Bevat tekst").strong());
        ui.label(RichText::new("alleen meldingen met deze tekst, bijv. amstelveen of boelelaan (leeg = alles)").weak());
        ui.add(egui::TextEdit::singleline(&mut self.push.tekst).hint_text("bijv. amstelveen").desired_width(f32::INFINITY));
        ui.add_space(8.0);

        ui.checkbox(&mut self.push.opschaling, "⚠ Altijd bij grote inzet")
            .on_hover_text("GRIP, (zeer) grote brand, middelbrand, MMT/traumaheli — ongeacht de filters hierboven");
        ui.add_space(8.0);

        ui.label(RichText::new("Volg eenheden (capcodes)").strong());
        ui.label(RichText::new("altijd melden bij deze capcodes, bijv. je eigen kazerne (komma-gescheiden, leeg = uit)").weak());
        if ui.add(egui::TextEdit::singleline(&mut self.push_capcodes_in).hint_text("bijv. 120101, 302231").desired_width(f32::INFINITY)).changed() {
            self.push.capcodes = self
                .push_capcodes_in
                .split(|c: char| !c.is_ascii_digit())
                .filter(|s| !s.is_empty())
                .filter_map(|s| s.parse::<u32>().ok())
                .collect();
        }
        ui.add_space(8.0);

        let kop = match self.push.regios.as_slice() {
            [] => "Regio: heel Nederland".to_string(),
            [r] => format!("Regio: {}", regio::naam(*r)),
            v => format!("Regio: {} gekozen", v.len()),
        };
        egui::CollapsingHeader::new(RichText::new(kop).strong()).id_salt("push_regio").default_open(true).show(ui, |ui| {
            if ui.small_button("heel Nederland").clicked() {
                self.push.regios.clear();
            }
            for (n, naam) in regio::alle() {
                let mut aan = self.push.regios.contains(&n);
                if ui.checkbox(&mut aan, naam).changed() {
                    self.push.regios.retain(|x| *x != n);
                    if aan {
                        self.push.regios.push(n);
                        self.push.regios.sort_unstable();
                    }
                }
            }
        });

        if self.push != voor {
            self.push_opslaan();
        }
    }

    /// Bewaart het pushfilter en meldt het (met het FCM-token) opnieuw aan bij de server. Alleen op Android.
    #[cfg(target_os = "android")]
    fn push_opslaan(&self) {
        let Some(dir) = android_files_dir() else { return };
        if let Ok(json) = serde_json::to_string(&self.push) {
            let _ = std::fs::write(dir.join("push_filter.json"), json);
        }
        let token = std::fs::read_to_string(dir.join("fcm_token.txt")).unwrap_or_default().trim().to_string();
        if token.is_empty() {
            log::warn!("pushfilter opgeslagen, maar nog geen FCM-token beschikbaar");
            return;
        }
        let body = serde_json::json!({
            "token": token,
            "regios": self.push.regios,
            "disciplines": self.push.disciplines,
            "prio": self.push.prio,
            "tekst": self.push.tekst.trim(),
            "capcodes": self.push.capcodes,
            "opschaling": self.push.opschaling,
        })
        .to_string();
        let mut req = ehttp::Request::post(format!("{}/api/fcm/aanmelden", self.basis), body.into_bytes());
        // Vervang de headers: `post` zet standaard text/plain, en de server verwacht application/json.
        req.headers = ehttp::Headers::new(&[("Accept", "*/*"), ("Content-Type", "application/json")]);
        ehttp::fetch(req, move |r| match r {
            Ok(res) if res.ok => log::info!("pushfilter bijgewerkt"),
            Ok(res) => log::warn!("pushfilter: {} {}", res.status, res.status_text),
            Err(e) => log::warn!("pushfilter versturen: {e}"),
        });
    }

    #[cfg(not(target_os = "android"))]
    fn push_opslaan(&self) {}

    /// Android: als een getikte pushmelding een melding-id heeft achtergelaten (open_melding.txt, door de
    /// Kotlin-trampoline), die melding ophalen en openen — net als een deel-deeplink in de webversie.
    #[cfg(target_os = "android")]
    fn open_wachtende_melding(&mut self, ctx: &egui::Context) {
        let Some(dir) = android_files_dir() else { return };
        let pad = dir.join("open_melding.txt");
        let Ok(id) = std::fs::read_to_string(&pad) else { return };
        let _ = std::fs::remove_file(&pad);
        let id = id.trim().to_string();
        if id.is_empty() {
            return;
        }
        log::info!("pushmelding openen: {id}");
        self.haal(ctx, &format!("/api/melding/{}", geo::urlencode(&id)), move |r: Result<Option<Melding>, String>| {
            Inbox::Diep { incident: None, r: r.map(|o| o.into_iter().collect()) }
        });
    }

    fn lijst(&mut self, ui: &mut egui::Ui) {
        let is_smal = crate::stijl::smal(ui.ctx());
        self.mobiel_snelfilters(ui);
        ui.add_space(4.0);
        let mut bundel_open: Option<String> = None;
        let nu = ui.input(|i| i.time);
        let mut klik = None;
        let mut popup = None;
        let mut naar_kaart: Option<String> = None;
        let mut gedeeld = false;
        let mut toon_meer = false;
        let totaal = self.meldingen.len();
        let max_toon = self.lijst_limiet.min(totaal);
        let p = crate::stijl::Palet::van(ui);
        egui::ScrollArea::vertical().auto_shrink(false).show_viewport(ui, |ui, viewport| {
            // Item-spacing buiten de kaarten op 0 zodat onze hoogte-schattingen pixel-exact overeenkomen.
            let basis_spacing = ui.spacing().item_spacing;
            ui.spacing_mut().item_spacing.y = 0.0;
            let buffer = 200.0;
            let y_min = viewport.top() - buffer;
            let y_max = viewport.bottom() + buffer;
            let mut y = 0.0f32;
            let mut skip_boven = 0.0f32;
            let mut skip_onder = 0.0f32;
            let mut boven_klaar = false;
            let breedte = ui.available_width();
            let gap = 4.0;

            for m in self.meldingen.iter().take(max_toon) {
                // "In de buurt" (web): afstand tot de eigen locatie; buiten de straal overslaan.
                #[cfg(target_arch = "wasm32")]
                let afstand = if self.buurt {
                    self.mijn_positie.and_then(|mij| m.locatie.as_ref().map(|l| afstand_km(mij, (l.lat, l.lon))))
                } else {
                    None
                };
                #[cfg(target_arch = "wasm32")]
                if self.buurt && self.mijn_positie.is_some() {
                    match afstand {
                        Some(d) if d <= self.buurt_straal_km => {}
                        _ => continue,
                    }
                }
                let sel = self.geselecteerd.as_deref() == Some(&m.id);
                let h_schatting = match self.lijst_hoogtes.get(&m.id) {
                    Some(&(was_sel, h)) if was_sel == sel => h,
                    _ => if sel { 145.0 } else { 62.0 },
                };
                if y + h_schatting < y_min {
                    skip_boven += h_schatting + gap;
                    y += h_schatting + gap;
                    continue;
                }
                if y > y_max {
                    skip_onder += h_schatting + gap;
                    y += h_schatting + gap;
                    continue;
                }
                if !boven_klaar {
                    if skip_boven > 0.0 {
                        ui.allocate_exact_size(egui::vec2(breedte, skip_boven), egui::Sense::hover());
                    }
                    boven_klaar = true;
                }

                let vers = self.vers.get(&m.id).map(|t| (1.0 - (nu - t) / 30.0).clamp(0.0, 1.0) as f32);
                let mut fill = p.vlak;
                if let Some(v) = vers {
                    fill = fill.lerp_to_gamma(vers_kleur(ui), v * 0.8);
                    // 4 fps volstaat voor een 30 s fade en spaart flink accu op telefoons
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
                }
                let rand = if sel {
                    fill = p.accent_bg;
                    Stroke::new(1.5, p.accent)
                } else {
                    Stroke::new(1.0, p.rand)
                };
                // De hele melding is aanklikbaar (selecteren, uitklappen en de kaart ernaast erop centreren).
                // Een scope met `sense` registreert zijn klikvlak vóór de inhoud, zodat knoppen erin aanklikbaar blijven.
                let kaart_r = ui.scope_builder(egui::UiBuilder::new().id_salt(("melding", &m.id)).sense(egui::Sense::click()), |ui| {
                    ui.spacing_mut().item_spacing = basis_spacing;
                    ui.style_mut().interaction.selectable_labels = false;
                    egui::Frame::new()
                        .fill(fill)
                        .stroke(rand)
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin { left: 10, right: 8, top: if sel { 7 } else { 5 }, bottom: if sel { 7 } else { 5 } })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(tijd_kort(&m.tijd)).monospace());
                                badge(ui, &m.discipline, discipline_kleur(&m.discipline));
                                if m.prio != Prio::Unknown {
                                    badge(ui, m.prio.as_str(), prio_kleur(m.prio));
                                }
                                if sel {
                                    if let Some(a) = adres(&m.tekst) {
                                        let tex = crate::iconen::textuur(ui.ctx());
                                        let (r, resp) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
                                        if resp.hovered() {
                                            ui.painter().rect_filled(r, 4.0, p.vlak2);
                                        }
                                        crate::iconen::teken(
                                            ui.painter(),
                                            &tex,
                                            crate::iconen::index("ui-kaartpin"),
                                            r.shrink(3.0),
                                            p.accent,
                                        );
                                        if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("kaart: {}", a.tekst())).clicked() {
                                            if is_smal {
                                                naar_kaart = Some(m.id.clone());
                                            } else {
                                                popup = Some((m.clone(), a));
                                            }
                                        }
                                    }
                                }
                                if let Some(pl) = &m.plaats {
                                    ui.label(RichText::new(pl).strong());
                                }
                                #[cfg(target_arch = "wasm32")]
                                if let Some(d) = afstand {
                                    ui.label(RichText::new(format!("📍 {d:.1} km")).small().weak());
                                }
                                if sel {
                                    if let Some(l) = m.locatie.as_ref().filter(|l| !l.gemeente.is_empty() && m.plaats.as_deref() != Some(l.gemeente.as_str())) {
                                        ui.label(RichText::new(format!("gem. {}", l.gemeente)).small())
                                            .on_hover_text(format!("{} ({})", l.naam, l.precisie));
                                    }
                                }
                                if let Some(i) = &m.incident {
                                    crate::iconen::klein(ui, Some(i), discipline_kleur(&m.discipline), 15.0);
                                    ui.label(RichText::new(p2000_model::incident::soort_naam(i)).small().strong().color(amber(ui)));
                                }
                                if let (Some(b), Some(n)) = (&m.bundel, m.bundel_n.filter(|n| *n >= 2)) {
                                    if ui.small_button(format!("🔗 {n}")).on_hover_text(format!("incident: {n} meldingen op deze plek")).clicked() {
                                        bundel_open = Some(b.clone());
                                    }
                                }
                                if sel {
                                    if let Some(z) = &m.ziekenhuis {
                                        ui.label(RichText::new(format!("→ {z}")).small()).on_hover_text("bestemming (ziekenhuis)");
                                    }
                                    let tex = crate::iconen::textuur(ui.ctx());
                                    let (r, resp) = ui.allocate_exact_size(egui::vec2(46.0, 18.0), egui::Sense::click());
                                    ui.painter().rect(r, 4.0, if resp.hovered() { p.accent_bg } else { p.vlak2 }, Stroke::new(0.8, p.rand), egui::StrokeKind::Inside);
                                    crate::iconen::teken(
                                        ui.painter(),
                                        &tex,
                                        crate::iconen::index("ui-deel"),
                                        egui::Rect::from_center_size(egui::pos2(r.left() + 10.0, r.center().y), egui::vec2(11.0, 11.0)),
                                        p.zacht,
                                    );
                                    ui.painter().text(
                                        egui::pos2(r.left() + 19.0, r.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        "deel",
                                        egui::FontId::proportional(11.0),
                                        p.tekst,
                                    );
                                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("deel deze melding (link met kaartje)").clicked() {
                                        deel_link(ui.ctx(), &format!("{}/melding/{}", self.basis, m.id));
                                        gedeeld = true;
                                    }
                                    if let Some(r) = m.regio {
                                        ui.label(RichText::new(regio::naam(r)).small().weak())
                                            .on_hover_text("veiligheidsregio (afgeleid uit plaats of eenheidsnummer)");
                                    }
                                }
                                if m.beschadigd {
                                    ui.label(RichText::new("⚠ bitfouten").small().weak());
                                }
                            });
                            meldingtekst(ui, &m.tekst, if sel { 15.0 } else { 14.0 });
                            if sel {
                                if let Some(w) = &m.weer {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 4.0;
                                        let (rect, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                                        let tex = crate::iconen::textuur(ui.ctx());
                                        crate::iconen::teken(
                                            ui.painter(),
                                            &tex,
                                            crate::iconen::index("ui-regen"),
                                            rect,
                                            ui.visuals().weak_text_color(),
                                        );
                                        ui.label(RichText::new(w.kort()).small().weak())
                                            .on_hover_text(format!("weer bij binnenkomst (Open-Meteo); windstoten {:.0} km/u", w.windstoten_kmh));
                                    });
                                }
                                // Eenheden (capcode.nl) met omschrijving; overige capcodes kaal
                                for e in &m.eenheden {
                                    ui.label(RichText::new(format!("• {}", e.kort())).small())
                                        .on_hover_text(format!("{} · {} · capcode.nl", e.discipline, e.regio));
                                }
                                let kaal: Vec<String> = m
                                    .capcodes
                                    .iter()
                                    .filter(|c| !m.eenheden.iter().any(|e| e.capcode == **c))
                                    .map(|c| format!("{c:07}"))
                                    .collect();
                                let mut onder = kaal.join(" ");
                                if !onder.is_empty() {
                                    onder += "  ·  ";
                                }
                                onder += &m.nodes.join(", ");
                                if let Some(r) = m.rssi {
                                    onder += &format!("  ·  {r:.0} dBm");
                                }
                                ui.label(RichText::new(onder).small().weak());
                            }
                        })
                });
                if kaart_r.response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    klik = Some(m.id.clone());
                }
                // Gekleurde streep links
                let rect = kaart_r.inner.response.rect;
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(rect.min, egui::vec2(4.0, rect.height())),
                    egui::CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 },
                    discipline_kleur(&m.discipline),
                );
                let gemeten = rect.height();
                self.lijst_hoogtes.insert(m.id.clone(), (sel, gemeten));
                y += gemeten + gap;
                ui.add_space(gap);
            }
            if !boven_klaar && skip_boven > 0.0 {
                ui.allocate_exact_size(egui::vec2(breedte, skip_boven), egui::Sense::hover());
            }
            if skip_onder > 0.0 {
                ui.allocate_exact_size(egui::vec2(breedte, skip_onder), egui::Sense::hover());
            }
            ui.spacing_mut().item_spacing = basis_spacing;
            ui.add_space(6.0);
            if self.laden {
                ui.spinner();
            } else if self.meldingen.is_empty() {
                crate::stijl::lege_staat(ui, "Geen meldingen", "Pas de filters aan of wacht op nieuwe P2000-oproepen.");
            } else if max_toon < totaal {
                let nog = (totaal - max_toon).min(100);
                if ui.button(format!("Toon nog {nog} ({max_toon} van {totaal} getoond)")).clicked() {
                    toon_meer = true;
                }
            } else if !self.alles_geladen && ui.button("Meer laden").clicked() {
                klik = Some(String::new());
            }
        });
        if toon_meer {
            self.lijst_limiet += 100;
        }
        if let Some((m, a)) = popup {
            open_popup(&mut self.popups, &m, a);
        }
        if let Some(id) = naar_kaart {
            self.selecteer(id);
            self.tab = Tab::Kaart;
        }
        if gedeeld {
            self.toasts.push(crate::stijl::Toast::info("Link gekopieerd — plak 'm in WhatsApp", nu));
        }
        if let Some(b) = bundel_open {
            self.open_bundel(ui.ctx(), b);
        }
        match klik {
            Some(id) if id.is_empty() => self.meer(ui.ctx()),
            Some(id) => self.selecteer(id),
            None => {}
        }
    }

    fn open_bundel(&mut self, ctx: &egui::Context, id: String) {
        if !self.bundels.iter().any(|b| b.0 == id) {
            self.bundels.push((id.clone(), None));
            let pad = format!("/api/bundel/{}", geo::urlencode(&id));
            self.haal(ctx, &pad, move |r| Inbox::Bundel(id, r));
        }
    }

    /// Incidentvensters: tijdlijn van alle meldingen in een bundel.
    fn bundelvensters(&mut self, ctx: &egui::Context) {
        let mut dicht = Vec::new();
        for (i, (id, inhoud)) in self.bundels.iter().enumerate() {
            let mut open = true;
            let n = inhoud.as_ref().and_then(|r| r.as_ref().ok()).map_or(0, |v| v.len());
            egui::Window::new(format!("🔗 Incident ({n} meldingen)"))
                .id(egui::Id::unique(("p2000-bundel", id.as_str())))
                .open(&mut open)
                .default_size([520.0, 360.0])
                .default_pos([200.0 + 30.0 * i as f32, 120.0 + 30.0 * i as f32])
                .show(ctx, |ui| match inhoud {
                    None => {
                        ui.spinner();
                    }
                    Some(Err(e)) => {
                        ui.label(format!("laden mislukt: {e}"));
                    }
                    Some(Ok(v)) => {
                        let tijd = |m: &Melding| DateTime::parse_from_rfc3339(&m.tijd).ok();
                        if let (Some(a), Some(b)) = (v.first().and_then(tijd), v.last().and_then(tijd)) {
                            let mut caps: Vec<u32> = v.iter().flat_map(|m| m.capcodes.iter().copied()).collect();
                            caps.sort_unstable();
                            caps.dedup();
                            let plek = v.iter().find_map(|m| m.locatie.as_ref()).map_or(String::new(), |l| l.naam.clone());
                            ui.label(RichText::new(format!("{plek} · duur {} min · {} capcodes", (b - a).num_minutes(), caps.len())).strong());
                        }
                        ui.separator();
                        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                            for m in v {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(tijd_kort(&m.tijd)).monospace());
                                    badge(ui, &m.discipline, discipline_kleur(&m.discipline));
                                    if let Some(s) = &m.incident {
                                        crate::iconen::klein(ui, Some(s), discipline_kleur(&m.discipline), 15.0);
                                        ui.label(RichText::new(p2000_model::incident::soort_naam(s)).small().strong());
                                    }
                                });
                                meldingtekst(ui, &m.tekst, 13.0);
                                for e in &m.eenheden {
                                    ui.label(RichText::new(format!("• {}", e.kort())).small().weak());
                                }
                                ui.add_space(6.0);
                            }
                        });
                    }
                });
            if !open {
                dicht.push(id.clone());
            }
        }
        self.bundels.retain(|b| !dicht.contains(&b.0));
    }

    fn selecteer(&mut self, id: String) {
        if let Some(pos) =
            self.meldingen.iter().find(|m| m.id == id).and_then(|m| geo::positie(m, &self.geo))
        {
            self.kaart.center_at(pos);
            if self.kaart.zoom() < 12.0 {
                let _ = self.kaart.set_zoom(13.0);
            }
        }
        self.geselecteerd = Some(id);
    }

    fn kaart(&mut self, ui: &mut egui::Ui) {
        let punten: Vec<_>;
        let zonder;
        if self.replay.aan {
            if self.replay.herladen && !self.replay.laden {
                self.replay.begin_laden();
                self.replay_pagina(ui.ctx(), None);
            }
            self.replay.stap(ui.input(|i| i.stable_dt).min(0.1) as f64);
            if self.replay.speelt {
                ui.ctx().request_repaint();
            }
            // Adressen opzoeken in afspeelvolgorde
            let termen: Vec<String> = self.replay.komend().filter_map(geo::nog_zoeken).collect();
            self.geo.vraag(termen.into_iter(), &self.tx, ui.ctx());
            punten = self
                .replay
                .zichtbaar()
                .filter_map(|(m, vers)| {
                    let p = geo::positie(m, &self.geo)?;
                    let mut punt = kaartpunt(m, p, self.geselecteerd.as_deref() == Some(&m.id));
                    punt.dekking = 0.3 + 0.7 * vers;
                    punt.vers = ((vers - 0.9) * 10.0).max(0.0);
                    Some(punt)
                })
                .collect();
            zonder = self.replay.meldingen.iter().filter(|m| !geo::plaatsbaar(&m.1)).count();
        } else {
            // Geocoding voor de zichtbare meldingen (nieuwste eerst)
            let termen: Vec<String> = self.meldingen.iter().filter_map(geo::nog_zoeken).collect();
            self.geo.vraag(termen.into_iter(), &self.tx, ui.ctx());
            punten = self
                .meldingen
                .iter()
                .filter_map(|m| {
                    let p = geo::positie(m, &self.geo)?;
                    Some(kaartpunt(m, p, self.geselecteerd.as_deref() == Some(&m.id)))
                })
                .collect();
            zonder = self.meldingen.len() - punten.len();
        }
        // Posten → incident van de gekozen melding (uit de lijst of de replay)
        let gekozen = self.geselecteerd.as_ref().and_then(|id| {
            self.meldingen.iter().find(|m| &m.id == id).or_else(|| self.replay.meldingen.iter().map(|m| &m.1).find(|m| &m.id == id))
        });
        let mut lijnen: Vec<(Position, Position, String)> = Vec::new();
        if let Some((m, doel)) = gekozen.and_then(|m| Some((m, geo::positie(m, &self.geo)?))) {
            for e in &m.eenheden {
                if let Some(p) = &e.post {
                    if !lijnen.iter().any(|l| l.2 == p.plaats) {
                        lijnen.push((lon_lat(p.lon, p.lat), doel, p.plaats.clone()));
                    }
                }
            }
        }
        // Buienradar-overlay: periodiek het nieuwste radarframe ophalen.
        if self.buienradar && ui.input(|i| i.time) - self.radar_gehaald > 300.0 {
            self.haal_radar(ui.ctx());
        }
        // Windy-stijl windlaag (Open-Meteo): elke 15 min verversen zolang de laag aan staat.
        if self.wind_tonen && ui.input(|i| i.time) - self.wind_gehaald > 900.0 {
            self.wind_gehaald = ui.input(|i| i.time);
            let tx = self.tx.clone();
            let ctx = ui.ctx().clone();
            ehttp::fetch(ehttp::Request::get(crate::wind::url()), move |res| {
                let uit = match res {
                    Ok(r) if r.ok => crate::wind::parse(&r.bytes),
                    Ok(r) => Err(format!("wind HTTP {}", r.status)),
                    Err(e) => Err(e),
                };
                let _ = tx.send(Inbox::Wind(uit));
                ctx.request_repaint();
            });
        }
        // Luchtkwaliteit (Open-Meteo Air Quality): elke 30 min verversen zolang de laag aan staat.
        if self.lucht_tonen && ui.input(|i| i.time) - self.lucht_gehaald > 1800.0 {
            self.lucht_gehaald = ui.input(|i| i.time);
            let tx = self.tx.clone();
            let ctx = ui.ctx().clone();
            ehttp::fetch(ehttp::Request::get(crate::lagen::aq_url()), move |res| {
                let uit = match res {
                    Ok(r) if r.ok => crate::lagen::parse_aq(&r.bytes),
                    Ok(r) => Err(format!("lucht HTTP {}", r.status)),
                    Err(e) => Err(e),
                };
                let _ = tx.send(Inbox::Lucht(uit));
                ctx.request_repaint();
            });
        }
        // Verkeer/files (`/api/verkeer`): elke 2 min verversen zolang de laag aan staat.
        if self.verkeer_tonen && ui.input(|i| i.time) - self.verkeer_gehaald > 120.0 {
            self.verkeer_gehaald = ui.input(|i| i.time);
            self.haal(ui.ctx(), "/api/verkeer", Inbox::Verkeer);
        }
        // KNMI weerwaarschuwingen (`/api/waarschuwingen`): elke 10 min verversen zolang de laag aan staat.
        if self.waarschuwingen_tonen && ui.input(|i| i.time) - self.waarschuwingen_gehaald > 600.0 {
            self.waarschuwingen_gehaald = ui.input(|i| i.time);
            self.haal(ui.ctx(), "/api/waarschuwingen", Inbox::Waarschuwingen);
        }
        // Optionele masten-, kazernes- en ziekenhuizenlagen pas ophalen als de gebruiker ze aanzet.
        if self.masten_tonen && !self.masten_gehaald {
            self.masten_gehaald = true;
            self.haal(ui.ctx(), "/api/masten", Inbox::Masten);
        }
        if self.kazernes_tonen && !self.kazernes_gehaald {
            self.kazernes_gehaald = true;
            self.haal(ui.ctx(), "/api/kazernes", Inbox::Kazernes);
        }
        if self.ziekenhuizen_tonen && !self.ziekenhuizen_gehaald {
            self.ziekenhuizen_gehaald = true;
            self.haal(ui.ctx(), "/api/ziekenhuizen", Inbox::Ziekenhuizen);
        }
        if self.politie_tonen && !self.politie_gehaald {
            self.politie_gehaald = true;
            self.haal(ui.ctx(), "/api/politie", Inbox::Politie);
        }
        if self.redding_tonen && !self.redding_gehaald {
            self.redding_gehaald = true;
            self.haal(ui.ctx(), "/api/redding", Inbox::Redding);
        }
        let mut klik = None;
        let nl = lon_lat(5.29, 52.13);
        // Rookpluim-/gaswolk-kegel bij geselecteerde brand-/stank-/gevaarlijke-stofmelding (weer van de melding of live windveld)
        let pluim = self
            .geselecteerd
            .as_ref()
            .and_then(|id| self.meldingen.iter().find(|m| &m.id == id))
            .filter(|m| crate::wind::heeft_pluim(m.incident.as_deref()))
            .and_then(|m| {
                let pos = geo::positie(m, &self.geo)?;
                if let Some(w) = &m.weer {
                    Some(crate::wind::Rookpluim { oorsprong: pos, wind_van_deg: w.windrichting, kmh: w.wind_kmh, stoten: w.windstoten_kmh })
                } else {
                    let wp = self.wind_veld.as_ref()?.op(pos.y(), pos.x())?;
                    Some(crate::wind::Rookpluim { oorsprong: pos, wind_van_deg: wp.dir_deg, kmh: wp.kmh, stoten: wp.stoten })
                }
            });
        let basis_tegels = if self.luchtfoto { &mut self.luchtfoto_tegels } else { &mut self.tegels };
        let mut map = Map::new(Some(basis_tegels), &mut self.kaart, nl).double_click_to_zoom(true);
        if self.buienradar {
            if let Some(r) = self.radar_tegels.as_mut() {
                map = map.with_layer(r, 0.7);
            }
        }
        if self.seamap_tonen {
            map = map.with_layer(&mut self.seamap_tegels, 0.9);
        }
        let mut map = map
            .with_plugin(Grenzen { laag: self.kaartlaag, nadruk: self.filter.regios.clone() })
            .with_plugin(crate::lagen::WaarschuwingenLaag { lijst: if self.waarschuwingen_tonen { self.waarschuwingen_lijst.clone() } else { Vec::new() } })
            .with_plugin(crate::lagen::LuchtkwaliteitLaag { veld: if self.lucht_tonen { self.lucht_veld.clone() } else { None } })
            .with_plugin(crate::wind::WindLaag { veld: if self.wind_tonen { self.wind_veld.clone() } else { None } })
            .with_plugin(crate::lagen::VerkeerLaag { punten: if self.verkeer_tonen { self.verkeer_punten.clone() } else { Vec::new() } });
        if self.steunpunten_tonen {
            let mut posten: Vec<(String, Position)> = Vec::new();
            let mut gezien = std::collections::HashSet::new();
            for m in &self.meldingen {
                for e in &m.eenheden {
                    if let Some(po) = &e.post {
                        if gezien.insert(po.plaats.clone()) {
                            posten.push((po.plaats.clone(), lon_lat(po.lon, po.lat)));
                        }
                    }
                }
            }
            map = map.with_plugin(crate::lagen::Steunpunten { posten });
        }
        if let Some(pl) = pluim {
            map = map.with_plugin(pl);
        }
        let map = map
            .with_plugin(Posten { lijnen })
            .with_plugin(Masten { lijst: if self.masten_tonen { self.masten.clone() } else { Vec::new() } })
            .with_plugin(HulpdienstLaag {
                lijst: if self.kazernes_tonen { self.kazernes.clone() } else { Vec::new() },
                kleur: Color32::from_rgb(220, 58, 62),
                label_zoom: 12.5,
                stip_zoom: 10.0,
            })
            .with_plugin(ZiekenhuizenLaag { lijst: if self.ziekenhuizen_tonen { self.ziekenhuizen.clone() } else { Vec::new() } })
            .with_plugin(HulpdienstLaag {
                lijst: if self.politie_tonen { self.politie.clone() } else { Vec::new() },
                kleur: Color32::from_rgb(40, 110, 230),
                label_zoom: 12.5,
                stip_zoom: 10.0,
            })
            .with_plugin(HulpdienstLaag {
                lijst: if self.redding_tonen { self.redding.clone() } else { Vec::new() },
                kleur: Color32::from_rgb(255, 140, 0),
                label_zoom: 11.0,
                stip_zoom: 8.5,
            })
            .with_plugin(Helis { lijst: if self.helis_tonen { self.helis.clone() } else { Vec::new() } });
        // Warmtekaart vervangt de losse markers (anders te druk); anders de gewone markers.
        if self.warmtekaart {
            let warm_punten: Vec<Position> = punten.iter().map(|p| p.pos).collect();
            ui.add(map.with_plugin(Warmtekaart { punten: warm_punten, tex: &mut self.warmte_tex }));
        } else {
            ui.add(map.with_plugin(Markers { punten, klik: &mut klik }));
        }
        let rect = ui.min_rect();
        // Compacte, inklapbare kaartlagen-kaart linksboven (teller geïntegreerd, zodat er meer kaart vrij blijft).
        let p = crate::stijl::Palet::van(ui);
        let kaart_smal = crate::stijl::smal(ui.ctx());
        egui::Area::new(egui::Id::unique("p2000-kaartlaag"))
            .fixed_pos(rect.left_top() + egui::vec2(8.0, 8.0))
            .show(ui.ctx(), |ui| {
                if kaart_smal {
                    ui.set_max_width((rect.width() - 16.0).max(240.0));
                }
                egui::Frame::new()
                    .fill(p.vlak.gamma_multiply(0.96))
                    .stroke(Stroke::new(1.0, p.rand))
                    .corner_radius(11.0)
                    .shadow(crate::stijl::schaduw(p.donker))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let label = if self.kaart_paneel_open {
                                "⏷ Kaartlagen".to_string()
                            } else if self.replay.aan {
                                "▶ Kaartlagen · replay".to_string()
                            } else {
                                format!("▶ Kaartlagen · {zonder} zonder adres")
                            };
                            if ui.add(egui::Button::new(RichText::new(label).small().strong()).fill(Color32::TRANSPARENT).stroke(Stroke::NONE)).clicked() {
                                self.kaart_paneel_open = !self.kaart_paneel_open;
                            }
                            if !self.kaart_paneel_open {
                                ui.separator();
                                let tex = crate::iconen::textuur(ui.ctx());
                                let (r, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                                crate::iconen::teken(ui.painter(), &tex, crate::iconen::index("mast"), r, p.accent);
                                let mast_lbl = if self.masten_gehaald {
                                    format!("{}", self.masten.len())
                                } else {
                                    "masten".to_string()
                                };
                                ui.checkbox(&mut self.masten_tonen, RichText::new(mast_lbl).small())
                                    .on_hover_text("opstelpunten / masten tonen");
                                let (r, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                                crate::iconen::teken(ui.painter(), &tex, crate::iconen::index("heli"), r, p.tekst);
                                ui.checkbox(&mut self.helis_tonen, RichText::new(format!("{}", self.helis.len())).small())
                                    .on_hover_text("live helikopters (ADS-B)");
                            }
                        });
                        if self.kaart_paneel_open {
                            ui.add_space(4.0);
                            if !self.replay.aan {
                                ui.label(RichText::new(format!("{zonder} meldingen zonder adres niet op de kaart")).small().color(p.zacht));
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new("Presets:").small().color(p.zacht));
                                if ui.small_button("Brand").on_hover_text("luchtfoto + wind + luchtkwaliteit").clicked() {
                                    self.luchtfoto = true;
                                    self.wind_tonen = true;
                                    self.lucht_tonen = true;
                                }
                                if ui.small_button("Water").on_hover_text("vaargeulen + helikopters").clicked() {
                                    self.seamap_tonen = true;
                                    self.helis_tonen = true;
                                }
                                if ui.small_button("Weg").on_hover_text("verkeer + helikopters").clicked() {
                                    self.verkeer_tonen = true;
                                    self.helis_tonen = true;
                                }
                                if ui.small_button("Reset").on_hover_text("alle extra overlays uit").clicked() {
                                    self.luchtfoto = false;
                                    self.warmtekaart = false;
                                    self.wind_tonen = false;
                                    self.buienradar = false;
                                    self.lucht_tonen = false;
                                    self.waarschuwingen_tonen = false;
                                    self.masten_tonen = false;
                                    self.seamap_tonen = false;
                                    self.steunpunten_tonen = false;
                                    self.verkeer_tonen = false;
                                }
                            });
                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Kaart:").small());
                                ui.selectable_value(&mut self.replay.aan, false, RichText::new("live").small());
                                ui.selectable_value(&mut self.replay.aan, true, RichText::new("replay").small())
                                    .on_hover_text("een dag terugkijken, met de filters van de lijst");
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Achtergrond:").small());
                                ui.selectable_value(&mut self.luchtfoto, false, RichText::new("kaart").small());
                                ui.selectable_value(&mut self.luchtfoto, true, RichText::new("luchtfoto").small())
                                    .on_hover_text("PDOK Luchtfoto HR (tot ~8 cm/px, handig op diepe zoom)");
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Grenzen:").small());
                                for (l, naam) in Laag::ALLE {
                                    ui.selectable_value(&mut self.kaartlaag, l, RichText::new(naam).small());
                                }
                            });
                            ui.separator();
                            ui.label(RichText::new("WEER & LUCHT").size(9.5).strong().color(p.zacht));
                            ui.horizontal_wrapped(|ui| {
                                let tex = crate::iconen::textuur(ui.ctx());
                                let (r, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                                crate::iconen::teken(ui.painter(), &tex, crate::iconen::index("ui-wind"), r, p.accent);
                                ui.checkbox(&mut self.wind_tonen, RichText::new("wind").small())
                                    .on_hover_text("Windy-stijl windstroomlijnen en neerslag (Open-Meteo, werkt op alle zoomlagen)");
                                let (r, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                                crate::iconen::teken(ui.painter(), &tex, crate::iconen::index("ui-regen"), r, p.tekst);
                                ui.checkbox(&mut self.buienradar, RichText::new("buienradar").small())
                                    .on_hover_text("neerslagradar (RainViewer) als overlay");
                                ui.checkbox(&mut self.lucht_tonen, RichText::new("luchtkwaliteit").small())
                                    .on_hover_text("Open-Meteo Air Quality: PM2.5, PM10, NO₂ en European AQI");
                                ui.checkbox(&mut self.waarschuwingen_tonen, RichText::new("KNMI-alerts").small())
                                    .on_hover_text("KNMI weerwaarschuwingen (code geel/oranje/rood; vereist KNMI_API_KEY op de server)");
                            });
                            ui.label(RichText::new("INFRASTRUCTUUR & LAGEN").size(9.5).strong().color(p.zacht));
                            ui.horizontal_wrapped(|ui| {
                                let tex = crate::iconen::textuur(ui.ctx());
                                let (r, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                                crate::iconen::teken(ui.painter(), &tex, crate::iconen::index("heli"), r, p.tekst);
                                ui.checkbox(&mut self.helis_tonen, RichText::new(format!("helikopters ({})", self.helis.len())).small())
                                    .on_hover_text("live via ADS-B; traumaheli's, politie en kustwacht als ze een transponder uitzenden");
                                let (r, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                                crate::iconen::teken(ui.painter(), &tex, crate::iconen::index("mast"), r, p.accent);
                                let mast_lbl = if self.masten_gehaald { format!("masten ({})", self.masten.len()) } else { "masten".to_string() };
                                ui.checkbox(&mut self.masten_tonen, RichText::new(mast_lbl).small())
                                    .on_hover_text("optionele opstelpunten uit /api/masten (C2000/P2000 staat niet in het Antenneregister)");
                                ui.checkbox(&mut self.seamap_tonen, RichText::new("vaargeulen").small())
                                    .on_hover_text("OpenSeaMap-overlay: boeien, vaargeulen, havens");
                                ui.checkbox(&mut self.steunpunten_tonen, RichText::new("MMT/posten").small())
                                    .on_hover_text("4 Lifeliner-bases (H) + unieke posten uit de meldingen");
                                let kaz_lbl = if self.kazernes_gehaald { format!("kazernes ({})", self.kazernes.len()) } else { "kazernes".to_string() };
                                ui.checkbox(&mut self.kazernes_tonen, RichText::new(kaz_lbl).small())
                                    .on_hover_text("exacte brandweerkazernes uit OpenStreetMap (/api/kazernes, ODbL)");
                                let zkh_lbl = if self.ziekenhuizen_gehaald { format!("ziekenhuizen ({})", self.ziekenhuizen.len()) } else { "ziekenhuizen".to_string() };
                                ui.checkbox(&mut self.ziekenhuizen_tonen, RichText::new(zkh_lbl).small())
                                    .on_hover_text("ziekenhuizen en SEH (rood) uit OpenStreetMap (/api/ziekenhuizen, ODbL)");
                                let pol_lbl = if self.politie_gehaald { format!("politie ({})", self.politie.len()) } else { "politie".to_string() };
                                ui.checkbox(&mut self.politie_tonen, RichText::new(pol_lbl).small())
                                    .on_hover_text("politiebureaus uit OpenStreetMap (/api/politie, ODbL)");
                                let red_lbl = if self.redding_gehaald { format!("KNRM/redding ({})", self.redding.len()) } else { "KNRM/redding".to_string() };
                                ui.checkbox(&mut self.redding_tonen, RichText::new(red_lbl).small())
                                    .on_hover_text("KNRM- en reddingsstations uit OpenStreetMap (/api/redding, ODbL)");
                                ui.checkbox(&mut self.verkeer_tonen, RichText::new("verkeer").small())
                                    .on_hover_text("live files en wegwerkzaamheden langs de weg (ANWB via /api/verkeer)");
                                let (r, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                                crate::iconen::teken(ui.painter(), &tex, crate::iconen::index("ui-warmte"), r, p.rood);
                                ui.checkbox(&mut self.warmtekaart, RichText::new("warmtekaart").small())
                                    .on_hover_text("dichtheid van de zichtbare meldingen als gekleurde waas");
                                ui.checkbox(&mut self.legenda, RichText::new("legenda").small()).on_hover_text("wat de iconen betekenen");
                            });
                            if self.masten_tonen && self.masten_gehaald && self.masten.is_empty() {
                                ui.label(RichText::new("Geen mastdata geladen op de server (zie docs/ZENDERANALYSE.md).").small().weak());
                            }
                            if self.legenda {
                                ui.separator();
                                legenda(ui);
                            }
                            if self.replay.aan {
                                ui.separator();
                                self.replay.ticker(ui, discipline_kleur);
                            }
                        }
                    });
            });
        if self.replay.aan {
            // Bedieningsbalk onderaan
            let breedte = (rect.width() - 24.0).clamp(280.0, 720.0);
            egui::Area::new(egui::Id::unique("p2000-replay"))
                .fixed_pos(egui::pos2(rect.center().x - breedte / 2.0, rect.bottom() - 112.0))
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).inner_margin(8).show(ui, |ui| {
                        ui.set_width(breedte - 16.0);
                        self.replay.bediening(ui, zonder);
                    });
                });
        }
        // In- en uitzoomknoppen (+ / - / reset naar heel Nederland) rechtsonder op de kaart.
        {
            let max_zoom = if self.luchtfoto { 20.0 } else { 19.0 };
            const MIN_ZOOM: f64 = 5.0;
            let huidig = self.kaart.zoom();
            let knop = if kaart_smal { egui::vec2(38.0, 36.0) } else { egui::vec2(34.0, 32.0) };
            let (pivot, pos) = if kaart_smal && self.geselecteerd.is_some() {
                (egui::Align2::RIGHT_TOP, rect.right_top() + egui::vec2(-8.0, 54.0))
            } else {
                let onder = if self.replay.aan && rect.width() < 860.0 { 124.0 } else { 12.0 };
                (egui::Align2::RIGHT_BOTTOM, rect.right_bottom() + egui::vec2(-12.0, -onder))
            };
            egui::Area::new(egui::Id::unique("p2000-kaart-zoom"))
                .pivot(pivot)
                .fixed_pos(pos)
                .show(ui.ctx(), |ui| {
                    egui::Frame::new()
                        .fill(p.vlak.gamma_multiply(0.96))
                        .stroke(Stroke::new(1.0, p.rand))
                        .corner_radius(11.0)
                        .shadow(crate::stijl::schaduw(p.donker))
                        .inner_margin(egui::Margin::same(3))
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(0.0, 2.0);
                            let plus = ui
                                .add_enabled(
                                    huidig < max_zoom - 0.05,
                                    egui::Button::new(RichText::new("+").size(19.0).strong())
                                        .min_size(knop)
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE)
                                        .corner_radius(7.0),
                                )
                                .on_hover_text("Inzoomen (dubbelklik of Ctrl+scroll)");
                            if plus.clicked() {
                                let _ = self.kaart.set_zoom((huidig + 1.0).min(max_zoom));
                            }
                            let (r1, _) = ui.allocate_exact_size(egui::vec2(knop.x, 1.0), egui::Sense::hover());
                            ui.painter().line_segment([r1.left_center(), r1.right_center()], Stroke::new(1.0, p.rand));
                            let min = ui
                                .add_enabled(
                                    huidig > MIN_ZOOM + 0.05,
                                    egui::Button::new(RichText::new("-").size(19.0).strong())
                                        .min_size(knop)
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE)
                                        .corner_radius(7.0),
                                )
                                .on_hover_text("Uitzoomen (Ctrl+scroll)");
                            if min.clicked() {
                                let _ = self.kaart.set_zoom((huidig - 1.0).max(MIN_ZOOM));
                            }
                            let (r2, _) = ui.allocate_exact_size(egui::vec2(knop.x, 1.0), egui::Sense::hover());
                            ui.painter().line_segment([r2.left_center(), r2.right_center()], Stroke::new(1.0, p.rand));
                            let reset = ui
                                .add(
                                    egui::Button::new(RichText::new("↺").size(14.0).color(p.zacht))
                                        .min_size(egui::vec2(knop.x, knop.y - 4.0))
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE)
                                        .corner_radius(7.0),
                                )
                                .on_hover_text("Terug naar heel Nederland");
                            if reset.clicked() {
                                self.kaart.follow_my_position();
                                let _ = self.kaart.set_zoom(8.0);
                            }
                        });
                });
        }
        match klik {
            Some(KaartKlik::Melding(id)) => self.geselecteerd = Some(id),
            Some(KaartKlik::Cluster(p)) => {
                let zoom = self.kaart.zoom();
                self.kaart.center_at(p);
                let _ = self.kaart.set_zoom((zoom + 2.0).min(ZOOM_LOS + 1.0).max(zoom + 1.0));
            }
            None => {}
        }
        // Details van de geselecteerde melding (met sluitknop, soort-icoon en deel-knop).
        let gekozen = self.geselecteerd.as_ref().and_then(|id| {
            self.meldingen.iter().find(|m| &m.id == id).or_else(|| self.replay.meldingen.iter().map(|m| &m.1).find(|m| &m.id == id))
        }).cloned();
        if let Some(m) = gekozen {
            let mut open = true;
            let mut deel_url: Option<String> = None;
            let dkleur = discipline_kleur(&m.discipline);
            let render_inhoud = |ui: &mut egui::Ui, deel_url: &mut Option<String>| {
                ui.horizontal_wrapped(|ui| {
                    badge(ui, &m.discipline, dkleur);
                    if m.prio != Prio::Unknown {
                        badge(ui, m.prio.as_str(), prio_kleur(m.prio));
                    }
                    if let Some(i) = &m.incident {
                        crate::iconen::klein(ui, Some(i), dkleur, 15.0);
                        ui.label(RichText::new(p2000_model::incident::soort_naam(i)).small().strong().color(amber(ui)));
                    }
                });
                ui.add_space(3.0);
                meldingtekst(ui, &m.tekst, 13.5);
                if let Some(w) = &m.weer {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(13.0, 13.0), egui::Sense::hover());
                        let tex = crate::iconen::textuur(ui.ctx());
                        crate::iconen::teken(ui.painter(), &tex, crate::iconen::index("ui-regen"), rect, p.zacht);
                        ui.label(RichText::new(w.kort()).small().color(p.zacht));
                    });
                }
                for e in &m.eenheden {
                    ui.label(RichText::new(format!("• {}", e.kort())).small());
                }
                if m.incident.as_deref() == Some("traumaheli") {
                    let dichtst = geo::positie(&m, &self.geo).and_then(|d| {
                        self.helis
                            .iter()
                            .map(|h| (km(d.y(), d.x(), h.lat, h.lon), h))
                            .min_by(|a, b| a.0.total_cmp(&b.0))
                    });
                    match dichtst {
                        Some((d, h)) => ui.label(RichText::new(format!("🚁 dichtstbijzijnde heli: {} op {d:.0} km", h.naam())).small()),
                        None => ui.label(RichText::new("🚁 geen helikopter met ADS-B in de lucht").small().weak()),
                    };
                }
                let kaal: Vec<String> = m.capcodes.iter().filter(|c| !m.eenheden.iter().any(|e| e.capcode == **c)).map(|c| format!("{c:07}")).collect();
                if !kaal.is_empty() {
                    ui.label(RichText::new(kaal.join(" ")).small().color(p.zacht));
                }
                ui.add_space(4.0);
                if ui.small_button("Deel link").on_hover_text("kopieer deelbare link met kaartpreview").clicked() {
                    *deel_url = Some(format!("{}/melding/{}", self.basis, m.id));
                }
            };
            if kaart_smal {
                // Op mobiel: nette kaart onderaan de kaart (boven de onderbalk), niet over Kaartlagen heen.
                let onder_marge = if self.replay.aan { 120.0 } else { 8.0 };
                let breedte = (rect.width() - 16.0).max(240.0);
                let mut sluit = false;
                egui::Area::new(egui::Id::unique("p2000-melding-mobiel"))
                    .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -(ui.ctx().content_rect().bottom() - rect.bottom() + onder_marge)))
                    .order(egui::Order::Foreground)
                    .show(ui.ctx(), |ui| {
                        egui::Frame::new()
                            .fill(p.vlak.gamma_multiply(0.98))
                            .stroke(Stroke::new(1.2, dkleur))
                            .corner_radius(12.0)
                            .shadow(crate::stijl::schaduw(p.donker))
                            .inner_margin(egui::Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_width(breedte - 24.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(format!("{} · {}", tijd_kort(&m.tijd), m.discipline)).strong().color(leesbaar(ui, dkleur)));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("✖").clicked() {
                                            sluit = true;
                                        }
                                    });
                                });
                                ui.add_space(2.0);
                                egui::ScrollArea::vertical().max_height(210.0).auto_shrink([false, true]).show(ui, |ui| {
                                    render_inhoud(ui, &mut deel_url);
                                });
                            });
                    });
                if sluit {
                    open = false;
                }
            } else {
                egui::Window::new(RichText::new(format!("{} · {}", tijd_kort(&m.tijd), m.discipline)).color(leesbaar(ui, dkleur)))
                    .id(egui::Id::unique("p2000-melding"))
                    .open(&mut open)
                    .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-8.0, 8.0))
                    .collapsible(false)
                    .resizable(false)
                    .default_width(330.0)
                    .show(ui.ctx(), |ui| render_inhoud(ui, &mut deel_url));
            }
            if let Some(url) = deel_url {
                deel_link(ui.ctx(), &url);
                let nu = ui.input(|i| i.time);
                self.toasts.push(crate::stijl::Toast::info("Link gekopieerd — plak 'm in WhatsApp", nu));
            }
            if !open {
                self.geselecteerd = None;
            }
        }
    }

    fn statistiek(&mut self, ui: &mut egui::Ui) {
        let nu = ui.input(|i| i.time);
        ui.horizontal_wrapped(|ui| {
            ui.label("Periode:");
            for (u, naam) in [(24, "24 uur"), (24 * 7, "7 dagen"), (24 * 30, "30 dagen")] {
                if ui.selectable_label(self.stats_uren == u, naam).clicked() {
                    self.stats_uren = u;
                    self.stats_gehaald = f64::NEG_INFINITY;
                }
            }
            if ui.small_button("↻ Ververs").clicked() {
                self.stats_gehaald = f64::NEG_INFINITY;
            }
            if self.stats_gehaald.is_finite() {
                let oud = (nu - self.stats_gehaald).max(0.0) as u64;
                ui.label(RichText::new(format!("bijgewerkt {oud} s geleden")).small().weak());
            }
        });
        if nu - self.stats_gehaald > 60.0 {
            self.haal_stats(ui.ctx());
        }
        let Some(s) = &self.stats else {
            ui.spinner();
            return;
        };
        // In een verticale scroll zodat de grafiek onderaan ook op een smal (telefoon)scherm bereikbaar blijft.
        let mut kies_regio = None;
        let mut kies_incident = None;
        let mut kies_disc = None;
        let p = crate::stijl::Palet::van(ui);
        let pct = |a: u64, tot: u64| if tot > 0 { a as f32 * 100.0 / tot as f32 } else { 0.0 };
        let stats_kaart = |ui: &mut egui::Ui, titel: &str, tip: Option<&str>, inhoud: &mut dyn FnMut(&mut egui::Ui)| {
            ui.add_space(8.0);
            egui::Frame::new()
                .fill(p.vlak)
                .stroke(Stroke::new(1.0, p.rand))
                .corner_radius(10.0)
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let r = ui.label(RichText::new(titel).strong().size(15.0));
                    if let Some(t) = tip {
                        r.on_hover_text(t);
                    }
                    ui.add_space(4.0);
                    inhoud(ui);
                });
        };
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let a1 = s.per_prio.iter().find(|t| t.sleutel == "high").map_or(0, |t| t.aantal);
            let a1_pct = pct(a1, s.totaal);
            let per_uur = if s.uren > 0 { s.totaal as f32 / s.uren as f32 } else { 0.0 };
            let per_dag = per_uur * 24.0;
            let piek_uur = s.per_uur.iter().max_by_key(|t| t.aantal);
            let online = self.nodes.values().filter(|n| n.serial_connected && leeftijd_s(&n.updated_at).is_some_and(|s| s < NODE_TIMEOUT_S)).count();
            let mut kpis = vec![
                ("Meldingen", s.totaal.to_string(), p.tekst, Some(format!("~{per_dag:.0} / dag ({} u)", s.uren))),
                ("A1 / P1", a1.to_string(), prio_kleur(Prio::High), Some(format!("{a1_pct:.1}% van totaal"))),
                ("Gemiddeld", format!("{per_uur:.1}"), p.accent, Some("meldingen / uur".to_string())),
            ];
            if let Some(pk) = piek_uur {
                let lbl = pk.sleutel.replace('T', " ") + "h";
                kpis.push(("Piek-uur", pk.aantal.to_string(), amber(ui), Some(format!("{lbl} UTC"))));
            }
            kpis.push(("Ontvangers", format!("{online}/{}", self.nodes.len()), p.groen, Some("online".to_string())));
            crate::stijl::kpi_rij(ui, "stats_kpis", &kpis);

            let is_smal = ui.available_width() < 480.0;
            stats_kaart(ui, "Per discipline", Some("klik om op deze discipline te filteren"), &mut |ui| {
                let max = s.per_discipline.iter().map(|t| t.aantal).max().unwrap_or(1).max(1);
                let tot = s.per_discipline.iter().map(|t| t.aantal).sum::<u64>();
                if is_smal {
                    for t in &s.per_discipline {
                        ui.horizontal(|ui| {
                            if ui.link(RichText::new(&t.sleutel).color(leesbaar(ui, discipline_kleur(&t.sleutel)))).clicked() {
                                kies_disc = Some(t.sleutel.clone());
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(RichText::new(format!("{:.1}%", pct(t.aantal, tot))).small().weak());
                                ui.label(t.aantal.to_string());
                            });
                        });
                        ui.add(egui::ProgressBar::new(t.aantal as f32 / max as f32).fill(discipline_kleur(&t.sleutel)).desired_height(8.0));
                        ui.add_space(4.0);
                    }
                } else {
                    egui::Grid::new("per_discipline").num_columns(4).spacing([8.0, 4.0]).show(ui, |ui| {
                        for t in &s.per_discipline {
                            if ui.link(RichText::new(&t.sleutel).color(leesbaar(ui, discipline_kleur(&t.sleutel)))).clicked() {
                                kies_disc = Some(t.sleutel.clone());
                            }
                            ui.add(
                                egui::ProgressBar::new(t.aantal as f32 / max as f32)
                                    .fill(discipline_kleur(&t.sleutel))
                                    .desired_width(220.0),
                            );
                            ui.label(t.aantal.to_string());
                            ui.label(RichText::new(format!("{:.1}%", pct(t.aantal, tot))).small().weak());
                            ui.end_row();
                        }
                    });
                }
            });

            if !s.per_prio.is_empty() {
                stats_kaart(ui, "Per prioriteit", None, &mut |ui| {
                    let max = s.per_prio.iter().map(|t| t.aantal).max().unwrap_or(1).max(1);
                    let tot = s.per_prio.iter().map(|t| t.aantal).sum::<u64>();
                    let prio_info = |k: &str| match k {
                        "high" => ("A0 / A1 / P1 (hoog)", prio_kleur(Prio::High)),
                        "medium" => ("A2 / P2 (midden)", prio_kleur(Prio::Medium)),
                        "low" => ("B / P3 (laag)", prio_kleur(Prio::Low)),
                        _ => ("onbekend", Color32::from_gray(140)),
                    };
                    if is_smal {
                        for t in &s.per_prio {
                            let (naam, kleur) = prio_info(&t.sleutel);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(naam).color(leesbaar(ui, kleur)));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    ui.label(RichText::new(format!("{:.1}%", pct(t.aantal, tot))).small().weak());
                                    ui.label(t.aantal.to_string());
                                });
                            });
                            ui.add(egui::ProgressBar::new(t.aantal as f32 / max as f32).fill(kleur).desired_height(8.0));
                            ui.add_space(4.0);
                        }
                    } else {
                        egui::Grid::new("per_prio").num_columns(4).spacing([8.0, 4.0]).show(ui, |ui| {
                            for t in &s.per_prio {
                                let (naam, kleur) = prio_info(&t.sleutel);
                                ui.label(RichText::new(naam).color(leesbaar(ui, kleur)));
                                ui.add(egui::ProgressBar::new(t.aantal as f32 / max as f32).fill(kleur).desired_width(220.0));
                                ui.label(t.aantal.to_string());
                                ui.label(RichText::new(format!("{:.1}%", pct(t.aantal, tot))).small().weak());
                                ui.end_row();
                            }
                        });
                    }
                });
            }

            if !s.per_regio.is_empty() {
                stats_kaart(
                    ui,
                    "Per veiligheidsregio",
                    Some("zonder testoproepen en meldingen zonder herkenbare regio; klik om te filteren"),
                    &mut |ui| {
                        let max = s.per_regio.iter().map(|t| t.aantal).max().unwrap_or(1).max(1);
                        let tot = s.per_regio.iter().map(|t| t.aantal).sum::<u64>();
                        if is_smal {
                            for t in &s.per_regio {
                                let Ok(n) = t.sleutel.parse::<u8>() else { continue };
                                ui.horizontal(|ui| {
                                    if ui.link(regio::naam(n)).clicked() {
                                        kies_regio = Some(n);
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new(format!("{:.1}%", pct(t.aantal, tot))).small().weak());
                                        ui.label(t.aantal.to_string());
                                    });
                                });
                                ui.add(egui::ProgressBar::new(t.aantal as f32 / max as f32).desired_height(8.0));
                                ui.add_space(4.0);
                            }
                        } else {
                            egui::Grid::new("per_regio").num_columns(4).spacing([8.0, 4.0]).show(ui, |ui| {
                                for t in &s.per_regio {
                                    let Ok(n) = t.sleutel.parse::<u8>() else { continue };
                                    if ui.link(regio::naam(n)).clicked() {
                                        kies_regio = Some(n);
                                    }
                                    ui.add(egui::ProgressBar::new(t.aantal as f32 / max as f32).desired_width(220.0));
                                    ui.label(t.aantal.to_string());
                                    ui.label(RichText::new(format!("{:.1}%", pct(t.aantal, tot))).small().weak());
                                    ui.end_row();
                                }
                            });
                        }
                    },
                );
            }
            if !s.per_incident.is_empty() {
                stats_kaart(
                    ui,
                    "Per soort incident",
                    Some("zonder testoproepen; klik om te filteren"),
                    &mut |ui| {
                        let max = s.per_incident.iter().map(|t| t.aantal).max().unwrap_or(1).max(1);
                        let tot = s.per_incident.iter().map(|t| t.aantal).sum::<u64>();
                        if is_smal {
                            for t in &s.per_incident {
                                ui.horizontal(|ui| {
                                    if ui.link(p2000_model::incident::soort_naam(&t.sleutel)).clicked() {
                                        kies_incident = Some(t.sleutel.clone());
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(RichText::new(format!("{:.1}%", pct(t.aantal, tot))).small().weak());
                                        ui.label(t.aantal.to_string());
                                    });
                                });
                                ui.add(
                                    egui::ProgressBar::new(t.aantal as f32 / max as f32)
                                        .fill(Color32::from_rgb(200, 150, 70))
                                        .desired_height(8.0),
                                );
                                ui.add_space(4.0);
                            }
                        } else {
                            egui::Grid::new("per_incident").num_columns(4).spacing([8.0, 4.0]).show(ui, |ui| {
                                for t in &s.per_incident {
                                    if ui.link(p2000_model::incident::soort_naam(&t.sleutel)).clicked() {
                                        kies_incident = Some(t.sleutel.clone());
                                    }
                                    ui.add(
                                        egui::ProgressBar::new(t.aantal as f32 / max as f32)
                                            .desired_width(220.0)
                                            .fill(Color32::from_rgb(200, 150, 70)),
                                    );
                                    ui.label(t.aantal.to_string());
                                    ui.label(RichText::new(format!("{:.1}%", pct(t.aantal, tot))).small().weak());
                                    ui.end_row();
                                }
                            });
                        }
                    },
                );
            }
            let uur_titel = match piek_uur {
                Some(pk) => format!("Per uur (UTC) — piek: {} ({})", pk.sleutel.replace('T', " ") + "h", pk.aantal),
                None => "Per uur (UTC)".into(),
            };
            stats_kaart(ui, &uur_titel, None, &mut |ui| {
                let bars: Vec<egui_plot::Bar> = s
                    .per_uur
                    .iter()
                    .enumerate()
                    .map(|(i, t)| egui_plot::Bar::new(i as f64, t.aantal as f64).name(&t.sleutel).width(0.8))
                    .collect();
                let labels: Vec<String> = s.per_uur.iter().map(|t| t.sleutel.replace('T', " ") + "h").collect();
                egui_plot::Plot::new("per_uur")
                    .height(260.0)
                    .allow_scroll(false)
                    .allow_zoom(false)
                    .allow_drag(false)
                    .auto_bounds(egui::Vec2b::TRUE)
                    .include_y(0.0)
                    .x_axis_formatter(move |m, _| labels.get(m.value as usize).cloned().unwrap_or_default())
                    .show(ui, |p| p.bar_chart(egui_plot::BarChart::new("meldingen", bars).color(Color32::from_rgb(90, 140, 230))));
            });

            // Heatmap dag × uur: wanneer is het druk (UTC).
            if s.per_dag_uur.len() == 168 && s.per_dag_uur.iter().any(|&x| x > 0) {
                let dagen = ["ma", "di", "wo", "do", "vr", "za", "zo"];
                let (piek_idx, piek_v) = s.per_dag_uur.iter().enumerate().max_by_key(|(_, v)| *v).map(|(i, v)| (i, *v)).unwrap_or((0, 0));
                let hm_titel = format!("Druk per dag × uur (UTC) — piek: {} {:02}:00 ({piek_v})", dagen[piek_idx / 24], piek_idx % 24);
                stats_kaart(ui, &hm_titel, None, &mut |ui| {
                    let max = piek_v.max(1) as f32;
                    let (gap, labelw, headerh) = (2.0_f32, 24.0_f32, 14.0_f32);
                    let cel = ((ui.available_width() - labelw - 4.0) / 24.0 - gap).clamp(9.0, 13.0);
                    let w = labelw + 24.0 * (cel + gap);
                    let h = headerh + 7.0 * (cel + gap);
                    egui::ScrollArea::horizontal().id_salt("stats_heatmap").show(ui, |ui| {
                        let (resp, painter) = ui.allocate_painter(egui::vec2(w, h), egui::Sense::hover());
                        let o = resp.rect.min;
                        let zwak = ui.visuals().weak_text_color();
                        let tk = ui.visuals().text_color();
                        for u in (0..24).step_by(3) {
                            let x = o.x + labelw + u as f32 * (cel + gap);
                            painter.text(egui::pos2(x, o.y), egui::Align2::LEFT_TOP, format!("{u}"), egui::FontId::proportional(9.0), zwak);
                        }
                        for (di, naam) in dagen.iter().enumerate() {
                            let y = o.y + headerh + di as f32 * (cel + gap);
                            painter.text(egui::pos2(o.x, y + 1.0), egui::Align2::LEFT_TOP, *naam, egui::FontId::proportional(9.0), tk);
                            for u in 0..24usize {
                                let v = s.per_dag_uur[di * 24 + u];
                                let t = (v as f32 / max).clamp(0.0, 1.0).powf(0.6);
                                let kleur = if ui.visuals().dark_mode {
                                    Color32::from_rgb((25.0 + t * 65.0) as u8, (35.0 + t * 110.0) as u8, (45.0 + t * 195.0) as u8)
                                } else {
                                    Color32::from_rgb((230.0 - t * 200.0) as u8, (236.0 - t * 146.0) as u8, (245.0 - t * 45.0) as u8)
                                };
                                let x = o.x + labelw + u as f32 * (cel + gap);
                                let r = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(cel, cel));
                                painter.rect_filled(r, 2.0, kleur);
                            }
                        }
                        if let Some(p) = resp.hover_pos() {
                            let u = ((p.x - o.x - labelw) / (cel + gap)).floor() as i32;
                            let di = ((p.y - o.y - headerh) / (cel + gap)).floor() as i32;
                            if (0..24).contains(&u) && (0..7).contains(&di) {
                                let v = s.per_dag_uur[di as usize * 24 + u as usize];
                                resp.on_hover_text(format!("{} {:02}:00 (UTC) — {v} melding(en)", dagen[di as usize], u));
                            }
                        }
                    });
                });
            }
        });
        if let Some(n) = kies_regio {
            self.filter.regios = vec![n];
            self.filter_gewijzigd = Some(nu);
            self.tab = Tab::Live;
        }
        if let Some(k) = kies_incident {
            self.filter.incidenten = vec![k];
            self.filter_gewijzigd = Some(nu);
            self.tab = Tab::Live;
        }
        if let Some(d) = kies_disc {
            self.filter.disciplines = vec![d];
            self.filter_gewijzigd = Some(nu);
            self.tab = Tab::Live;
        }
    }
    /// "Nu bezig": gebundelde incidenten met recente activiteit, grote inzetten bovenaan.
    fn lopend_scherm(&mut self, ui: &mut egui::Ui) {
        let nu = ui.input(|i| i.time);
        if nu - self.lopend_gehaald > 20.0 {
            self.haal_lopend(ui.ctx());
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(20));
        }
        let mut herlaad_lopend = false;
        ui.horizontal_wrapped(|ui| {
            crate::stijl::pagina_kop(ui, "Nu bezig", None);
            for (m, lbl) in [(15u32, "15 min"), (30, "30 min"), (60, "60 min"), (180, "3 uur")] {
                if ui.selectable_value(&mut self.lopend_minuten, m, lbl).changed() {
                    herlaad_lopend = true;
                }
            }
            if self.lopend_gehaald > f64::NEG_INFINITY && ui.small_button("↻").on_hover_text("nu verversen").clicked() {
                herlaad_lopend = true;
            }
        });
        if herlaad_lopend {
            self.haal_lopend(ui.ctx());
        }
        ui.add_space(6.0);
        {
            let p = crate::stijl::Palet::van(ui);
            let groot = self.lopend.iter().filter(|z| z.groot).count();
            let multi = self.lopend.iter().filter(|z| z.disciplines.len() >= 2).count();
            let kpis = [
                ("Lopend", self.lopend.len().to_string(), p.tekst, Some(format!("laatste {} min", self.lopend_minuten))),
                ("Grote inzet", groot.to_string(), p.rood, Some("8+ capcodes / 3+ disc.".to_string())),
                ("Multi-disc.", multi.to_string(), p.accent, Some("2+ disciplines".to_string())),
            ];
            crate::stijl::kpi_rij(ui, "lopend_kpis", &kpis);
        }
        ui.add_space(6.0);
        if self.lopend.is_empty() {
            crate::stijl::lege_staat(
                ui,
                "Rustig op dit moment",
                &format!("Geen lopende incidenten in de laatste {} minuten.", self.lopend_minuten),
            );
            if self.lopend_minuten < 180 {
                ui.add_space(6.0);
                ui.vertical_centered(|ui| {
                    if ui.button("Bekijk laatste 3 uur").clicked() {
                        self.lopend_minuten = 180;
                        self.haal_lopend(ui.ctx());
                    }
                });
            }
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.lopend_filter, 0, format!("Alle ({})", self.lopend.len()));
            let groot_n = self.lopend.iter().filter(|z| z.groot).count();
            let multi_n = self.lopend.iter().filter(|z| z.disciplines.len() >= 2).count();
            ui.selectable_value(&mut self.lopend_filter, 1, format!("Grote inzet ({groot_n})"));
            ui.selectable_value(&mut self.lopend_filter, 2, format!("Multi-disc. ({multi_n})"));
        });
        ui.add_space(4.0);
        // Grote inzetten eerst, daarbinnen nieuwste activiteit eerst (de lijst is al nieuwste-eerst).
        let mut volgorde: Vec<usize> = (0..self.lopend.len())
            .filter(|&i| match self.lopend_filter {
                1 => self.lopend[i].groot,
                2 => self.lopend[i].disciplines.len() >= 2,
                _ => true,
            })
            .collect();
        volgorde.sort_by_key(|&i| !self.lopend[i].groot);
        let mut klik_bundel = None;
        let mut klik_sel = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for &idx in &volgorde {
                let z = &self.lopend[idx];
                let m = &z.laatste;
                let fill = if z.groot {
                    if ui.visuals().dark_mode { Color32::from_rgb(70, 30, 30) } else { Color32::from_rgb(255, 218, 212) }
                } else {
                    ui.visuals().faint_bg_color
                };
                let r = egui::Frame::new()
                    .fill(fill)
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin { left: 10, right: 8, top: 6, bottom: 6 })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            if z.groot {
                                badge(ui, "GROTE INZET", Color32::from_rgb(220, 70, 60));
                            }
                            ui.label(RichText::new(tijd_kort(&m.tijd)).monospace())
                                .on_hover_text(format!("begonnen {}", tijd_kort(&z.begin)));
                            for d in &z.disciplines {
                                badge(ui, d, discipline_kleur(d));
                            }
                            if m.prio != Prio::Unknown {
                                badge(ui, m.prio.as_str(), prio_kleur(m.prio));
                            }
                            if let Some(p) = &m.plaats {
                                ui.label(RichText::new(p).strong());
                            } else if let Some(l) = m.locatie.as_ref().filter(|l| !l.woonplaats.is_empty()) {
                                ui.label(RichText::new(&l.woonplaats).strong());
                            }
                            if let Some(i) = &m.incident {
                                crate::iconen::klein(ui, Some(i), discipline_kleur(&m.discipline), 15.0);
                                ui.label(RichText::new(p2000_model::incident::soort_naam(i)).small().strong().color(amber(ui)));
                            }
                        });
                        meldingtekst(ui, &m.tekst, 14.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            ui.label(RichText::new(format!("{} eenheden", z.capcodes_n)).small().weak())
                                .on_hover_text("verschillende capcodes over alle meldingen van dit incident");
                            if z.meldingen_n >= 2 {
                                if ui.small_button(format!("🔗 {} meldingen", z.meldingen_n)).clicked() {
                                    klik_bundel = Some(z.id.clone());
                                }
                            }
                            if m.locatie.is_some() && ui.small_button("🗺 kaart").clicked() {
                                klik_sel = Some(m.id.clone());
                            }
                        });
                    });
                let rect = r.response.rect;
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(rect.min, egui::vec2(4.0, rect.height())),
                    egui::CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 },
                    discipline_kleur(z.disciplines.first().map_or("onbekend", |d| d.as_str())),
                );
                ui.add_space(4.0);
            }
            if self.lopend.is_empty() {
                ui.add_space(6.0);
                ui.label(if self.lopend_gehaald > f64::NEG_INFINITY { "Even rustig: geen lopende incidenten." } else { "Laden…" });
            }
        });
        if let Some(b) = klik_bundel {
            self.open_bundel(ui.ctx(), b);
        }
        if let Some(id) = klik_sel {
            self.selecteer(id);
            self.tab = Tab::Kaart;
        }
    }

    /// RainViewer-radarinfo ophalen (extern, niet via onze server) voor de buienradar-overlay.
    fn haal_radar(&mut self, ctx: &egui::Context) {
        self.radar_gehaald = ctx.input(|i| i.time);
        let (tx, ctx2) = (self.tx.clone(), ctx.clone());
        ehttp::fetch(ehttp::Request::get("https://api.rainviewer.com/public/weather-maps.json"), move |r| {
            let r = r.and_then(|r| {
                if r.ok {
                    r.json::<RadarInfo>().map_err(|e| e.to_string())
                } else {
                    Err(format!("{} {}", r.status, r.status_text))
                }
            });
            let _ = tx.send(Inbox::Radar(r));
            ctx2.request_repaint();
        });
    }

    /// Externe feeds (RSS/Atom) via de server-proxy ophalen voor de wallboard-ticker.
    fn haal_feeds(&mut self, ctx: &egui::Context) {
        self.wallboard_feed_gehaald = ctx.input(|i| i.time);
        self.wallboard_items.clear();
        for url in self.wallboard_feeds.clone() {
            let pad = format!("/api/feed?url={}", geo::urlencode(&url));
            self.haal(ctx, &pad, Inbox::Feed);
        }
    }

    /// Klok (tijd, datum) voor de wallboard; op het web uit de browser, anders leeg.
    fn klok(&self) -> (String, String) {
        #[cfg(target_arch = "wasm32")]
        {
            let s = js_klok();
            let (t, d) = s.split_once('|').unwrap_or(("", ""));
            return (t.to_string(), d.to_string());
        }
        #[cfg(not(target_arch = "wasm32"))]
        (String::new(), String::new())
    }

    /// Wallboard-/narrowcasting-weergave: schermvullend, grote tekst, zelf-verversend.
    fn wallboard_scherm(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let nu = ui.input(|i| i.time);
        if nu - self.lopend_gehaald > 20.0 {
            self.haal_lopend(&ctx);
        }
        if !self.wallboard_feeds.is_empty() && nu - self.wallboard_feed_gehaald > 300.0 {
            self.haal_feeds(&ctx);
        }
        ctx.request_repaint_after(std::time::Duration::from_secs(1)); // klok + ticker lopen

        let breed = ui.available_width() > 900.0;
        let (tijd, datum) = self.klok();

        egui::Panel::top("wb_kop").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if !tijd.is_empty() {
                    ui.label(RichText::new(&tijd).size(40.0).strong());
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new(&datum).size(16.0).weak());
                    });
                }
                ui.add_space(16.0);
                let (kleur, tekst) = match &self.ws {
                    Verbinding::Open(..) => (Color32::from_rgb(60, 200, 90), "live".to_string()),
                    Verbinding::Bezig(..) => (Color32::from_rgb(235, 170, 30), "verbinden…".to_string()),
                    Verbinding::Weg(_, e) => (Color32::from_rgb(220, 50, 50), format!("offline ({e})")),
                };
                stip(ui, kleur);
                ui.label(RichText::new(format!("P2000 {tekst}")).size(22.0).strong());
                ui.add_space(16.0);
                ui.label(RichText::new(format!("🔴 {} nu bezig", self.lopend.len())).size(20.0).color(if ui.visuals().dark_mode { Color32::from_rgb(230, 120, 120) } else { Color32::from_rgb(180, 30, 30) }));

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(RichText::new("✕").size(20.0)).on_hover_text("wallboard sluiten").clicked() {
                        self.wallboard = false;
                    }
                    if ui.button(RichText::new("⛶").size(20.0)).on_hover_text("volledig scherm").clicked() {
                        #[cfg(target_arch = "wasm32")]
                        js_fullscreen();
                    }
                    if ui.button(RichText::new("⚙").size(20.0)).on_hover_text("feeds beheren").clicked() {
                        self.wallboard_instel = !self.wallboard_instel;
                    }
                    if ui.button(RichText::new("🔎").size(20.0)).on_hover_text("filter op de wallboard").clicked() {
                        self.wallboard_filter_open = !self.wallboard_filter_open;
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                        let namen: Vec<String> = self.streams.iter().map(|(n, _)| n.clone()).collect();
                        ui.menu_button(RichText::new("📺").size(20.0), |ui| {
                            if ui.button("uit").clicked() {
                                self.stream_keuze = None;
                            }
                            for (i, naam) in namen.iter().enumerate() {
                                if ui.button(naam).clicked() {
                                    self.stream_keuze = Some(i);
                                }
                            }
                            if namen.is_empty() {
                                ui.label(RichText::new("voeg streams toe in ⚙").weak());
                            }
                        })
                        .response
                        .on_hover_text("livestream tonen");
                    }
                });
            });
            ui.add_space(6.0);
        });

        if self.wallboard_instel {
            let mut open = true;
            egui::Window::new("📰 Feeds voor de wallboard").open(&mut open).default_width(460.0).vscroll(true).show(ui.ctx(), |ui| {
                let mut gewijzigd = false;
                ui.horizontal(|ui| {
                    ui.label("Ticker wisselt elke");
                    ui.add(egui::Slider::new(&mut self.wallboard_ticker_sec, 3.0..=60.0).step_by(1.0).suffix(" s"));
                });
                ui.add_space(6.0);
                ui.separator();
                ui.label(RichText::new("Standaardfeeds").strong());
                for (naam, url) in STANDAARD_FEEDS {
                    let mut aan = self.wallboard_feeds.iter().any(|f| f.as_str() == url);
                    if ui.checkbox(&mut aan, naam).changed() {
                        self.wallboard_feeds.retain(|f| f.as_str() != url);
                        if aan {
                            self.wallboard_feeds.push(url.to_string());
                        }
                        gewijzigd = true;
                    }
                }
                ui.add_space(8.0);
                ui.separator();
                ui.label(RichText::new("Eigen feeds (RSS/Atom-URL)").strong());
                let eigen: Vec<String> =
                    self.wallboard_feeds.iter().filter(|f| !STANDAARD_FEEDS.iter().any(|(_, u)| *u == f.as_str())).cloned().collect();
                for f in eigen {
                    ui.horizontal(|ui| {
                        if ui.small_button("✕").clicked() {
                            self.wallboard_feeds.retain(|x| x != &f);
                            gewijzigd = true;
                        }
                        ui.label(RichText::new(&f).weak());
                    });
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.wallboard_feed_in).hint_text("https://…/rss").desired_width(300.0));
                    if ui.button("Toevoegen").clicked() && self.wallboard_feed_in.trim().starts_with("http") {
                        let u = self.wallboard_feed_in.trim().to_string();
                        if !self.wallboard_feeds.contains(&u) {
                            self.wallboard_feeds.push(u);
                        }
                        self.wallboard_feed_in.clear();
                        gewijzigd = true;
                    }
                });
                if gewijzigd {
                    self.wallboard_feed_gehaald = f64::NEG_INFINITY; // meteen opnieuw ophalen
                }

                // --- Livestreams (web): YouTube-live, embed-URL of .m3u8 ---
                ui.add_space(10.0);
                ui.separator();
                ui.label(RichText::new("📺 Livestreams").strong());
                ui.label(RichText::new("YouTube-live-URL, een embed-URL of een .m3u8 (HLS). Kies met de 📺-knop.").weak());
                let mut verwijder = None;
                for (i, (naam, url)) in self.streams.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.small_button("✕").clicked() {
                            verwijder = Some(i);
                        }
                        ui.label(naam);
                        ui.label(RichText::new(url).weak().small());
                    });
                }
                if let Some(i) = verwijder {
                    self.streams.remove(i);
                    if self.stream_keuze == Some(i) {
                        self.stream_keuze = None;
                    }
                }
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.stream_in_naam).hint_text("naam").desired_width(100.0));
                    ui.add(egui::TextEdit::singleline(&mut self.stream_in_url).hint_text("https://… of .m3u8").desired_width(240.0));
                    if ui.button("Toevoegen").clicked() && self.stream_in_url.trim().starts_with("http") {
                        let naam = if self.stream_in_naam.trim().is_empty() { format!("stream {}", self.streams.len() + 1) } else { self.stream_in_naam.trim().to_string() };
                        self.streams.push((naam, self.stream_in_url.trim().to_string()));
                        self.stream_in_naam.clear();
                        self.stream_in_url.clear();
                    }
                });
            });
            if !open {
                self.wallboard_instel = false;
            }
        }
        if self.wallboard_filter_open {
            let mut open = true;
            let scherm = ui.ctx().content_rect();
            egui::Window::new("🔎 Filter op de wallboard")
                .open(&mut open)
                .default_size([360.0, scherm.height() * 0.8])
                .vscroll(true)
                .show(ui.ctx(), |ui| self.filters(ui));
            if !open {
                self.wallboard_filter_open = false;
            }
        }

        // Livestream in een zwevend, versleepbaar venster; de HTML-video ligt over de inhoud (web-only).
        #[cfg(target_arch = "wasm32")]
        {
            let toon = self.stream_keuze.and_then(|i| self.streams.get(i).cloned());
            if self.stream_keuze.is_some() && toon.is_none() {
                self.stream_keuze = None;
            }
            if let Some((naam, url)) = toon {
                let mut open = true;
                let scherm = ui.ctx().content_rect();
                let ir = egui::Window::new(format!("📺 {naam}"))
                    .open(&mut open)
                    .default_size([480.0, 300.0])
                    .default_pos([(scherm.width() - 500.0).max(20.0), 80.0])
                    .resizable(true)
                    .show(ui.ctx(), |ui| {
                        let r = ui.available_rect_before_wrap();
                        ui.allocate_rect(r, egui::Sense::hover());
                        r
                    });
                match ir.and_then(|x| x.inner) {
                    Some(r) => js_video(&url, r.min.x, r.min.y, r.width().max(1.0), r.height().max(1.0)),
                    None => js_video_hide(),
                }
                if !open {
                    self.stream_keuze = None;
                    js_video_hide();
                }
            } else {
                js_video_hide();
            }
        }

        if breed {
            egui::Panel::right("wb_kaart").resizable(false).exact_size(ui.available_width() * 0.42).show(ui, |ui| {
                // Gewone kaart: warmtekaart/buienradar zijn via de knoppen op de kaart zelf aan/uit te zetten.
                self.kaart(ui);
            });
        }
        if !self.wallboard_items.is_empty() {
            egui::Panel::bottom("wb_ticker").resizable(true).default_size(150.0).show(ui, |ui| {
                let sec = self.wallboard_ticker_sec.max(3.0);
                let i = ((nu / sec) as usize) % self.wallboard_items.len();
                let (titel, bron, inhoud, afb) = self.wallboard_items[i].clone();
                let aantal = self.wallboard_items.len();
                let basis = self.basis.clone();
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.add_space(6.0);
                    ui.horizontal_top(|ui| {
                        if !afb.is_empty() {
                            // Via de eigen proxy (geen CORS); loaders zijn in new() geïnstalleerd.
                            let url = format!("{basis}/api/img?url={}", geo::urlencode(&afb));
                            ui.add(egui::Image::new(url).fit_to_exact_size(egui::vec2(150.0, 100.0)).corner_radius(6.0));
                            ui.add_space(10.0);
                        }
                        ui.vertical(|ui| {
                            ui.label(RichText::new(format!("📰 {bron}  ·  {}/{aantal}", i + 1)).size(15.0).weak());
                            ui.label(RichText::new(&titel).size(24.0).strong());
                            if !inhoud.is_empty() {
                                ui.add_space(4.0);
                                ui.label(RichText::new(&inhoud).size(18.0));
                            }
                        });
                    });
                    ui.add_space(6.0);
                });
            });
        }
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for m in &self.meldingen {
                    let vers = self.vers.get(&m.id).map(|t| (1.0 - (nu - t) / 30.0).clamp(0.0, 1.0) as f32);
                    if vers.is_some() {
                        ui.ctx().request_repaint();
                    }
                    let mut fill = ui.visuals().faint_bg_color;
                    if let Some(v) = vers {
                        fill = fill.lerp_to_gamma(vers_kleur(ui), v * 0.9);
                    }
                    egui::Frame::new().fill(fill).corner_radius(6.0).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(tijd_kort(&m.tijd)).monospace().size(22.0));
                            ui.label(RichText::new(format!(" {} ", m.discipline)).size(20.0).strong().background_color(discipline_kleur(&m.discipline)).color(Color32::BLACK));
                            if m.prio != Prio::Unknown {
                                ui.label(RichText::new(format!(" {} ", m.prio.as_str())).size(20.0).strong().background_color(prio_kleur(m.prio)).color(Color32::BLACK));
                            }
                            if let Some(p) = &m.plaats {
                                ui.label(RichText::new(p).size(22.0).strong());
                            } else if let Some(l) = m.locatie.as_ref().filter(|l| !l.gemeente.is_empty()) {
                                ui.label(RichText::new(&l.gemeente).size(22.0).strong());
                            }
                        });
                        ui.label(RichText::new(&m.tekst).size(24.0));
                    });
                    ui.add_space(4.0);
                }
            });
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.verwerk(&ctx);
        #[cfg(target_arch = "wasm32")]
        self.volg_hash(&ctx);

        // Web: de HTML eromheen (laadscherm, 🔔-paneel, adresbalk) in hetzelfde thema als de app.
        #[cfg(target_arch = "wasm32")]
        {
            let donker = ui.visuals().dark_mode;
            if self.html_thema != Some(donker) {
                self.html_thema = Some(donker);
                html_thema(donker);
            }
        }

        // Android: zodra Kotlin het FCM-token heeft weggeschreven, het bewaarde pushfilter één keer met de
        // server synchroniseren. Zo is wat de app toont leidend (en niet een verouderde registratie).
        #[cfg(target_os = "android")]
        if !self.push_gesynct {
            if let Some(dir) = android_files_dir() {
                if dir.join("fcm_token.txt").exists() {
                    self.push_opslaan();
                    self.push_gesynct = true;
                } else {
                    ctx.request_repaint_after(std::time::Duration::from_secs(1));
                }
            } else {
                self.push_gesynct = true;
            }
        }

        // Android: een getikte pushmelding opent de bijbehorende melding (open_melding.txt).
        #[cfg(target_os = "android")]
        self.open_wachtende_melding(&ctx);

        // Web: eigen locatie volgen voor "in de buurt".
        #[cfg(target_arch = "wasm32")]
        if self.buurt {
            if !self.buurt_gestart {
                js_volg_locatie();
                self.buurt_gestart = true;
            }
            let (la, lo) = (js_pos_lat(), js_pos_lon());
            if la.is_finite() && lo.is_finite() {
                self.mijn_positie = Some((la, lo));
            }
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }

        // Zonder regiofilter beslaan de "nieuwste 200" maar een kort venster (±100 min), waardoor rustige regio's
        // (bijv. het noorden) leeg lijken op de kaart. Dan automatisch wat verder terugladen tot een ruimer venster.
        if self.filter.regios.is_empty() && !self.alles_geladen && !self.laden && self.meldingen.len() < KAART_MIN {
            self.meer(&ctx);
        }

        // Filter pas toepassen als er even niet getypt is
        if let Some(t) = self.filter_gewijzigd {
            let nu = ctx.input(|i| i.time);
            if nu - t > 0.4 {
                self.filter_gewijzigd = None;
                self.herlaad(&ctx);
                self.replay.herladen = true;
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
        }
        // Sneltoetsen (Omnia/Valentia-patroon): `/` of Ctrl+K focust zoeken; Esc sluit de detailkaart.
        let heeft_focus = ctx.egui_wants_keyboard_input();
        let (zoek_toets, esc) = ctx.input(|i| {
            let ctrl_k = (i.modifiers.ctrl || i.modifiers.mac_cmd) && i.key_pressed(egui::Key::K);
            let slash = !heeft_focus && i.key_pressed(egui::Key::Slash);
            (ctrl_k || slash, i.key_pressed(egui::Key::Escape))
        });
        if zoek_toets {
            if crate::stijl::smal(&ctx) {
                self.filters_venster = true;
            } else {
                self.filters_dicht = false;
            }
            ctx.memory_mut(|m| m.request_focus(egui::Id::unique("p2000-zoek")));
        }
        if esc {
            if self.meer_venster || self.filters_venster || self.push_venster {
                self.meer_venster = false;
                self.filters_venster = false;
                self.push_venster = false;
            } else if self.geselecteerd.is_some() {
                self.geselecteerd = None;
            }
        }
        // Node-status verloopt ook zonder events
        ctx.request_repaint_after(std::time::Duration::from_secs(5));

        // Wallboard-/narrowcasting-modus: eigen schermvullende weergave.
        if self.wallboard {
            self.wallboard_scherm(ui);
            return;
        }
        // Buiten de wallboard: eventuele livestream-overlay verbergen.
        #[cfg(target_arch = "wasm32")]
        js_video_hide();

        let is_smal = crate::stijl::smal(ui.ctx());
        let kop_onder = egui::Panel::top("kop")
            .show(ui, |ui| {
                ui.add_space(if is_smal { 3.0 } else { 4.0 });
                self.kopbalk(ui);
                if let Some(f) = &self.fout {
                    ui.colored_label(ui.visuals().error_fg_color, f);
                }
                ui.add_space(2.0);
            })
            .response
            .rect
            .bottom();
        // Op mobiel: duim-vriendelijke onderbalk; op brede schermen: inklapbare linker navigatiezijbalk.
        let nav_boven = if is_smal {
            self.nav_onderbalk(ui)
        } else {
            self.nav_zijbalk(ui);
            ui.ctx().content_rect().bottom()
        };

        match self.weergave {
            Weergave::Tabbladen => self.tabbladen(ui),
            Weergave::Vensters => self.vensters(ui),
        }

        // Mobiele sheets: Filters, Pushmeldingen en Meer (strak, schermbreed, geen zwevende desktop-vensters).
        if is_smal {
            let mut open = self.filters_venster && matches!(self.tab, Tab::Live | Tab::Kaart | Tab::Tabel);
            crate::stijl::mobiel_sheet(ui.ctx(), "p2000-sheet-filters", "Filters", &mut open, kop_onder, nav_boven, |ui| {
                self.filters(ui);
            });
            if self.filters_venster && matches!(self.tab, Tab::Live | Tab::Kaart | Tab::Tabel) {
                self.filters_venster = open;
            }

            let mut open_push = self.push_venster;
            crate::stijl::mobiel_sheet(ui.ctx(), "p2000-sheet-push", "🔔 Pushmeldingen", &mut open_push, kop_onder, nav_boven, |ui| {
                self.push_instellingen(ui);
            });
            self.push_venster = open_push;

            let mut open_meer = self.meer_venster;
            crate::stijl::mobiel_sheet(ui.ctx(), "p2000-sheet-meer", "Meer & status", &mut open_meer, kop_onder, nav_boven, |ui| {
                self.meer_inhoud(ui);
            });
            self.meer_venster = open_meer;
        } else if self.push_venster {
            let mut open = true;
            let scherm = ui.ctx().content_rect();
            let top = kop_onder + 6.0;
            let max_h = (scherm.bottom() - top - 36.0).clamp(220.0, scherm.height() * 0.72);
            egui::Window::new("🔔 Pushmeldingen")
                .open(&mut open)
                .default_pos([8.0, top])
                .default_size([(scherm.width() - 24.0).min(460.0), max_h])
                .vscroll(true)
                .show(ui.ctx(), |ui| self.push_instellingen(ui));
            if !open {
                self.push_venster = false;
            }
        }

        // Kaartvensters van afzonderlijke meldingen
        for p in &mut self.popups {
            p.ui(&ctx, &mut self.geo, &mut self.tegels, &self.tx);
        }
        self.popups.retain(|p| p.open);
        self.bundelvensters(&ctx);

        // Korte meldingen onderin (SkirmTAK-stijl, zonder deprecated Id::new).
        crate::stijl::toon_toasts(&ctx, &mut self.toasts);
        self.deel_tijd = None;
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "filter", &self.filter);
        eframe::set_value(storage, "kaartlaag", &self.kaartlaag);
        eframe::set_value(storage, "luchtfoto", &self.luchtfoto);
        eframe::set_value(storage, "helis", &self.helis_tonen);
        eframe::set_value(storage, "tab", &self.tab);
        eframe::set_value(storage, "weergave", &self.weergave);
        eframe::set_value(storage, "vensters", &self.vensters);
        eframe::set_value(storage, "filters_dicht", &self.filters_dicht);
        eframe::set_value(storage, "tabel_kolommen", &self.tabel.zichtbaar);
        eframe::set_value(storage, "tabel_waar", &self.tabel.invoer);
        eframe::set_value(storage, "push", &self.push);
        eframe::set_value(storage, "filter_presets", &self.filter_presets);
        eframe::set_value(storage, "buurt_straal_km", &self.buurt_straal_km);
        eframe::set_value(storage, "scanner_spreek", &self.scanner_spreek);
        eframe::set_value(storage, "warmtekaart", &self.warmtekaart);
        eframe::set_value(storage, "kaart_paneel_open", &self.kaart_paneel_open);
        eframe::set_value(storage, "buienradar", &self.buienradar);
        eframe::set_value(storage, "wind_tonen", &self.wind_tonen);
        eframe::set_value(storage, "seamap_tonen", &self.seamap_tonen);
        eframe::set_value(storage, "lucht_tonen", &self.lucht_tonen);
        eframe::set_value(storage, "steunpunten_tonen", &self.steunpunten_tonen);
        eframe::set_value(storage, "verkeer_tonen", &self.verkeer_tonen);
        eframe::set_value(storage, "waarschuwingen_tonen", &self.waarschuwingen_tonen);
        eframe::set_value(storage, "wallboard_feeds", &self.wallboard_feeds);
        eframe::set_value(storage, "wallboard_ticker_sec", &self.wallboard_ticker_sec);
        eframe::set_value(storage, "streams", &self.streams);
        eframe::set_value(storage, "query", &self.query.invoer);
        eframe::set_value(storage, "thema_modus", &self.thema_modus);
        eframe::set_value(storage, "nav_compact", &self.nav_compact);
        eframe::set_value(storage, "masten_tonen", &self.masten_tonen);
        eframe::set_value(storage, "kazernes_tonen", &self.kazernes_tonen);
        eframe::set_value(storage, "ziekenhuizen_tonen", &self.ziekenhuizen_tonen);
        eframe::set_value(storage, "politie_tonen", &self.politie_tonen);
        eframe::set_value(storage, "redding_tonen", &self.redding_tonen);
        eframe::set_value(storage, "builder_vraag", &self.builder.vraag);
        eframe::set_value(storage, "builder_opgeslagen", &self.builder.opgeslagen);
    }
}

impl App {
    fn kaartzaken(&mut self) -> (&mut Tabel, Kaartzaken<'_>) {
        (
            &mut self.tabel,
            Kaartzaken {
                geo: &mut self.geo,
                tegels: &mut self.tegels,
                tx: &self.tx,
                popups: &mut self.popups,
                basis: &self.basis,
            },
        )
    }

    fn inhoud(&mut self, ui: &mut egui::Ui, tab: Tab) {
        match tab {
            Tab::Live => self.lijst(ui),
            Tab::Lopend => self.lopend_scherm(ui),
            Tab::Tabel => {
                let filter_waar = self.filter.to_waar();
                let (tabel, mut k) = self.kaartzaken();
                tabel.ui(ui, &mut k, &filter_waar);
            }
            Tab::Builder => {
                // Twee manieren in één tab: klikken (builder) of zelf SurrealQL schrijven
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut self.builder_sql, false, "Klikken")
                        .on_hover_text("query samenklikken: filters, groeperen, exporteren naar API/CSV/RSS");
                    ui.selectable_value(&mut self.builder_sql, true, "⌨ SurrealQL")
                        .on_hover_text("zelf een query schrijven (alleen lezen)");
                });
                ui.separator();
                if self.builder_sql {
                    self.query.ui(ui, &self.basis, &self.tx);
                } else if let Some(sql) = self.builder.ui(ui, &self.basis, &self.tx) {
                    self.query.invoer = sql;
                    self.builder_sql = true;
                }
            }
            Tab::Kaart => self.kaart(ui),
            Tab::Statistiek => self.statistiek(ui),
            Tab::Api => self.api.ui(ui, &self.basis, &self.tx),
        }
    }

    fn vensters(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::CentralPanel::default().show(ui, |ui| {
            if self.vensters.is_empty() {
                ui.centered_and_justified(|ui| {
                    ui.label(RichText::new("Kies bovenin welke vensters je wilt zien.").weak());
                });
            }
        });
        let open_vensters = self.vensters.clone();
        for (i, (tab, naam)) in TABS.iter().enumerate() {
            if !open_vensters.contains(tab) {
                continue;
            }
            let mut open = true;
            // Beginindeling (daarna onthoudt egui waar je ze neerzet): meldingen links, tabel en kaart rechts
            // onder elkaar, query en statistiek zwevend
            let scherm = ctx.content_rect();
            let (b, h) = (scherm.width(), scherm.height() - 60.0);
            let rechts = (b - 456.0).max(400.0);
            let (grootte, pos) = match tab {
                Tab::Live => ([420.0, h], [12.0, 52.0]),
                Tab::Lopend => ([440.0, h * 0.7], [40.0, 80.0]),
                Tab::Tabel => ([rechts, h * 0.55], [444.0, 52.0]),
                Tab::Kaart => ([rechts, h * 0.45 - 16.0], [444.0, 52.0 + h * 0.55 + 16.0]),
                Tab::Builder => ([860.0, 640.0], [190.0, 110.0]),
                Tab::Statistiek => ([560.0, 520.0], [220.0, 160.0]),
                Tab::Api => ([720.0, 600.0], [260.0, 90.0]),
            };
            egui::Window::new(*naam)
                .id(egui::Id::unique(("p2000-venster", i)))
                .open(&mut open)
                .default_size(grootte)
                .default_pos(pos)
                .resizable(true)
                .vscroll(false)
                .show(&ctx, |ui| {
                    if matches!(tab, Tab::Live | Tab::Tabel) {
                        egui::CollapsingHeader::new("Filters").default_open(false).show(ui, |ui| self.filters(ui));
                    }
                    self.inhoud(ui, *tab);
                });
            if !open {
                self.vensters.retain(|v| v != tab);
            }
        }
    }

    fn tabbladen(&mut self, ui: &mut egui::Ui) {
        let smal = crate::stijl::smal(ui.ctx());
        let breed = ui.available_width() > 1100.0;
        let met_filters = matches!(self.tab, Tab::Live | Tab::Kaart | Tab::Tabel);
        // Op bredere schermen: filters als (inklapbare) vaste zijbalk; op mobiel via `mobiel_sheet` in `App::ui`.
        if !smal && !self.filters_dicht && met_filters {
            egui::Panel::left("filters").resizable(false).exact_size(190.0).show(ui, |ui| {
                // Met de uitgeklapte regiolijst past het niet op elk scherm
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.add_space(6.0);
                    self.filters(ui);
                });
            });
        }
        match self.tab {
            Tab::Live if breed => {
                egui::Panel::right("kaart").resizable(true).default_size(ui.available_width() * 0.45).show(ui, |ui| {
                    self.kaart(ui)
                });
                egui::CentralPanel::default().show(ui, |ui| self.lijst(ui));
            }
            Tab::Live => {
                egui::CentralPanel::default().show(ui, |ui| self.lijst(ui));
            }
            Tab::Kaart => {
                egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| self.kaart(ui));
            }
            tab => {
                egui::CentralPanel::default().show(ui, |ui| self.inhoud(ui, tab));
            }
        }
    }
}
