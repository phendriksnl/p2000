//! Locatie van meldingen op de server: adres (of anders de woonplaats) uit de tekst → PDOK Locatieserver →
//! `locatie` (coördinaten, woonplaats, gemeente, provincie) en de regio op die plek (`p2000_model::grenzen`).
//!
//! Achtergrondtaak: elke 2 s een portie meldingen zonder locatie, nieuwste eerst (live meteen, oude daarna).
//! Antwoorden komen in tabel `geocache` (sleutel = zoekterm), zodat PDOK elk adres hooguit één keer ziet.
//! PDOK via `curl` (op de CoreMP135 aanwezig), zodat er geen TLS-bibliotheek gecross-compileerd hoeft te worden.

use std::time::Duration;

use anyhow::{anyhow, Result};
use p2000_model::api::{adres, Locatie, Weer};
use serde_json::{json, Value};
use tracing::{debug, info, warn};

use crate::db::Db;

/// Ophogen als de zoekregels veranderen: dan wordt alles opnieuw gelokaliseerd (cache blijft geldig per term).
/// 2: hectometerpalen en meldkamer-plaatscodes (SGRAVH, ROTTDM, ...). 3: bundelen tot incidenten.
/// 4: opgeslagen regio (uit de capcodes) als terugval voor plaatscodes; alleen meldingen zonder plek doen opnieuw mee.
pub const GEO_VERSIE: i64 = 4;
/// Bundelen: meldingen binnen zoveel minuten en meters horen bij hetzelfde incident.
const BUNDEL_MIN: i64 = 45;
const BUNDEL_M: f64 = 200.0;
const BUNDEL_M_SNELWEG: f64 = 900.0;
const PORTIE: i64 = 40;
/// Zoveel opvragingen bij PDOK tegelijk (vriendelijk blijven).
const GELIJKTIJDIG: usize = 4;

/// Wat er bij PDOK opgezocht wordt, preciest eerst.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Zoek {
    /// Hectometerpaal: weg en hectometernummer (`A12`, 78).
    Hm(String, u32),
    /// Adres (straat/postcode/plaats) en de plaats die PDOK moet teruggeven.
    Adres(String, Option<String>),
    /// Alleen een woonplaats (grof).
    Woonplaats(String),
}

impl Zoek {
    fn sleutel(&self) -> String {
        match self {
            Zoek::Hm(w, h) => format!("h|{w}|{h}"),
            Zoek::Adres(t, _) => format!("a|{t}"),
            Zoek::Woonplaats(n) => format!("w|{n}"),
        }
    }

    fn verwacht(&self) -> Option<&str> {
        match self {
            Zoek::Hm(..) => None,
            Zoek::Adres(_, p) => p.as_deref(),
            Zoek::Woonplaats(n) => Some(n),
        }
    }

    fn url(&self) -> String {
        let enc = |t: &str| -> String {
            t.bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
                    _ => format!("%{b:02X}"),
                })
                .collect()
        };
        let basis = "https://api.pdok.nl/bzk/locatieserver/search/v3_1/free?rows=1\
                     &fl=type,weergavenaam,centroide_ll,woonplaatsnaam,gemeentenaam,provincienaam";
        match self {
            Zoek::Hm(w, h) => format!("{basis}&fq=type:hectometerpaal&fq=wegnummer:{}&fq=hectometernummer:{h}&q=*", enc(w)),
            Zoek::Adres(t, _) => format!("{basis}&fq=type:(adres%20OR%20weg%20OR%20postcode)&q={}", enc(t)),
            Zoek::Woonplaats(n) => format!("{basis}&fq=type:woonplaats&q={}", enc(n)),
        }
    }
}

/// Wat er in de tekst te zoeken valt: hectometerpaal, anders adres (aangevuld met de plaats uit een meldkamer-
/// plaatscode als de tekst zelf geen plaats noemt), anders de woonplaats (of plaatscode).
/// `regio` is de opgeslagen regio van de melding (vaak uit de capcodes); de regio uit de tekst gaat voor.
fn zoekterm(tekst: &str, regio: Option<u8>) -> Option<Zoek> {
    use p2000_model::regio;
    if let Some((weg, hm)) = p2000_model::api::hectometer(tekst) {
        return Some(Zoek::Hm(weg, hm));
    }
    let code = regio::plaatscode_met_straat(tekst, regio::regio(tekst).or(regio));
    if let Some(mut a) = adres(tekst) {
        if a.plaats.is_none() {
            a.plaats = code.map(|c| c.0);
        }
        return Some(Zoek::Adres(a.zoekterm(), a.plaats.clone()));
    }
    // Meldkamerformaat: straat vóór de plaatscode
    if let Some((plaats, Some(straat))) = &code {
        return Some(Zoek::Adres(format!("{straat} {plaats}"), Some(plaats.clone())));
    }
    regio::plaatsnaam(tekst).or(code.map(|c| c.0)).map(Zoek::Woonplaats)
}

/// `POINT(lon lat)` → (lat, lon).
fn punt(s: &str) -> Option<(f64, f64)> {
    let (lon, lat) = s.strip_prefix("POINT(")?.strip_suffix(')')?.split_once(' ')?;
    Some((lat.parse().ok()?, lon.parse().ok()?))
}

/// PDOK-document → locatie; alleen als de woonplaats klopt met de plaats uit de tekst (als die er is).
fn naar_locatie(doc: &Value, verwacht: Option<&str>) -> Option<Locatie> {
    let (lat, lon) = punt(doc["centroide_ll"].as_str()?)?;
    let soort = doc["type"].as_str().unwrap_or_default().to_string();
    let naam = doc["weergavenaam"].as_str().unwrap_or_default().to_string();
    let woonplaats = match (doc["woonplaatsnaam"].as_str(), soort.as_str()) {
        (Some(w), _) => w.to_string(),
        (None, "hectometerpaal") => String::new(),
        (None, _) => naam.split(',').next().unwrap_or_default().trim().to_string(),
    };
    if let Some(v) = verwacht {
        let (v, w) = (v.to_lowercase(), woonplaats.to_lowercase());
        // "Den Haag" vs "'s-Gravenhage", "Koog aan de Zaan" vs "Koog aan de Zaan": deel van elkaar is genoeg
        let gelijk = |a: &str, b: &str| a.contains(b) || b.contains(a);
        if !gelijk(&v, &w) && !(v.contains("gravenhage") && w.contains("gravenhage")) {
            return None;
        }
    }
    Some(Locatie {
        lat,
        lon,
        precisie: soort,
        naam,
        woonplaats,
        gemeente: doc["gemeentenaam"].as_str().unwrap_or_default().to_string(),
        provincie: doc["provincienaam"].as_str().unwrap_or_default().to_string(),
    })
}

async fn pdok(z: &Zoek) -> Result<Option<Value>> {
    // Lage prioriteit: op de CoreMP135 (één kern) gaat de P2000-decoder altijd voor
    let uit = tokio::process::Command::new("nice")
        .args(["-n", "10", "curl", "-s", "-m", "15", "-A", "p2000-web (homelab)", &z.url()])
        .output()
        .await?;
    if !uit.status.success() {
        return Err(anyhow!("curl {}", uit.status));
    }
    let v: Value = serde_json::from_slice(&uit.stdout)?;
    Ok(v["response"]["docs"].get(0).cloned())
}

/// Locatie bij een zoekopdracht: uit de cache, anders PDOK (en dan in de cache).
async fn zoek(db: &Db, z: &Zoek) -> Result<Option<Locatie>> {
    let mut r = db.query("SELECT doc FROM type::record('geocache', $k)").bind(("k", z.sleutel())).await?;
    let gevonden: Vec<Value> = r.take(0)?;
    if let Some(c) = gevonden.into_iter().next() {
        let doc = c.get("doc").cloned().unwrap_or(Value::Null);
        return Ok(if doc.is_null() { None } else { naar_locatie(&doc, z.verwacht()) });
    }
    let doc = pdok(z).await?;
    db.query("UPSERT type::record('geocache', $k) CONTENT { doc: $doc, tijd: time::now() }")
        .bind(("k", z.sleutel()))
        .bind(("doc", doc.clone().unwrap_or(Value::Null)))
        .await?
        .check()?;
    Ok(doc.as_ref().and_then(|d| naar_locatie(d, z.verwacht())))
}

/// Eén portie: geeft het aantal behandelde meldingen. Verschillende zoektermen worden met `GELIJKTIJDIG` tegelijk
/// opgevraagd (op de CoreMP135 kost één opvraging bijna een seconde, vooral de TLS-handshake).
pub(crate) async fn portie(db: &Db, uit: Option<&tokio::sync::mpsc::Sender<String>>) -> Result<usize> {
    use futures_util::StreamExt;
    // Twee losse indexzoekacties in plaats van `geo_v = NONE OR geo_v < $v ORDER BY tijd DESC`: die haalde de hele
    // achterstand op om te sorteren (8,9 s per portie bij 14 000 meldingen, gemeten 26-12-2026). Nieuwe meldingen
    // (nog geen geo_v) eerst en nieuwste eerst; daarna de achterstand in indexvolgorde (0,4 s).
    const VELDEN: &str = "record::id(id) AS id, tekst, tijd, incident, test, discipline, prio, regio";
    let mut rijen: Vec<Value> = db
        .query(format!("SELECT {VELDEN} FROM melding WHERE geo_v = NONE ORDER BY tijd DESC LIMIT $n"))
        .bind(("n", PORTIE))
        .await?
        .take(0)?;
    if rijen.is_empty() {
        rijen = db
            .query(format!("SELECT {VELDEN} FROM melding WHERE geo_v < $v LIMIT $n"))
            .bind(("v", GEO_VERSIE))
            .bind(("n", PORTIE))
            .await?
            .take(0)?;
    }
    let werk: Vec<(String, Option<Zoek>, &Value)> = rijen
        .iter()
        .filter_map(|r| Some((r["id"].as_str()?.to_string(), zoekterm(r["tekst"].as_str()?, r["regio"].as_u64().and_then(|g| u8::try_from(g).ok())), r)))
        .collect();
    // Elke term één keer
    let mut termen: Vec<Zoek> = werk.iter().filter_map(|w| w.1.clone()).collect();
    termen.sort();
    termen.dedup();
    let antwoorden: Vec<(Zoek, Result<Option<Locatie>>)> = futures_util::stream::iter(termen)
        .map(|t| async move {
            let r = zoek(db, &t).await;
            (t, r)
        })
        .buffer_unordered(GELIJKTIJDIG)
        .collect()
        .await;
    let mut gevonden = std::collections::HashMap::new();
    for (t, r) in antwoorden {
        gevonden.insert(t, r?);
    }
    for (id, term, rij) in &werk {
        let mut m = json!({ "geo_v": GEO_VERSIE });
        let loc = term.as_ref().and_then(|t| gevonden.get(t)).cloned().flatten();
        if let Some(l) = &loc {
            // Regio op de plek zelf, als het preciezer is dan alleen een woonplaats
            if let Some(rg) = l.precies().then(|| p2000_model::grenzen::regio_op(l.lat, l.lon)).flatten() {
                m["regio"] = rg.into();
            }
            m["locatie"] = serde_json::to_value(l)?;
        }
        // Nieuwe melding (niet de inhaalslag) met een plek: doorgeven voor Home Assistant ("in de buurt")
        let geen_incident = matches!(rij["incident"].as_str(), Some("besteld" | "vws")) || rij["test"].as_bool() == Some(true);
        let vers = rij["tijd"]
            .as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            .is_some_and(|t| (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_minutes() < 10);
        // Weer erbij voor meldingen die live binnenkomen (oude: dat weer is niet meer "nu")
        if let (Some(l), true) = (&loc, vers) {
            match weer(db, l.lat, l.lon).await {
                Ok(Some(w)) => m["weer"] = serde_json::to_value(&w)?,
                Ok(None) => {}
                Err(e) => debug!("weer: {e:#}"),
            }
        }
        if let (Some(tx), Some(l), true, false) = (uit, &loc, vers, geen_incident) {
            let bericht = json!({
                "id": id, "tijd": rij["tijd"], "tekst": rij["tekst"], "discipline": rij["discipline"], "prio": rij["prio"],
                "incident": rij["incident"], "regio": m.get("regio").cloned().unwrap_or_else(|| rij["regio"].clone()),
                "lat": l.lat, "lon": l.lon, "precisie": l.precisie, "plek": l.naam, "gemeente": l.gemeente,
                "weer": m.get("weer").cloned(),
            });
            let _ = tx.try_send(bericht.to_string());
        }
        db.query("UPDATE type::record('melding', $id) MERGE $m").bind(("id", id.clone())).bind(("m", m)).await?.check()?;
        // Bundelen: alleen met een precieze plek, en niet voor ritten/standplaatsen of testoproepen
        if let (Some(l), Some(tijd), false) = (loc.filter(|l| l.precies()), rij["tijd"].as_str(), geen_incident) {
            bundelen(db, id, tijd, &l).await?;
        }
    }
    Ok(rijen.len())
}

/// Weer op een plek, nu (Open-Meteo); cache per vakje van 0,1° en per uur, zodat er weinig verzoeken nodig zijn.
async fn weer(db: &Db, lat: f64, lon: f64) -> Result<Option<Weer>> {
    let (la, lo) = ((lat * 10.0).round() / 10.0, (lon * 10.0).round() / 10.0);
    let sleutel = format!("{la:.1}|{lo:.1}|{}", chrono::Utc::now().format("%Y-%m-%dT%H"));
    let mut r = db.query("SELECT weer FROM type::record('weercache', $k)").bind(("k", sleutel.clone())).await?;
    let gevonden: Vec<Value> = r.take(0)?;
    if let Some(c) = gevonden.into_iter().next() {
        return Ok(serde_json::from_value(c["weer"].clone()).ok());
    }
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={la:.1}&longitude={lo:.1}&timezone=UTC\
         &current=temperature_2m,precipitation,wind_speed_10m,wind_direction_10m,wind_gusts_10m,weather_code"
    );
    let uit = tokio::process::Command::new("nice").args(["-n", "10", "curl", "-s", "-m", "15", &url]).output().await?;
    let v: Value = serde_json::from_slice(&uit.stdout).unwrap_or(Value::Null);
    let c = &v["current"];
    let w = (|| {
        Some(Weer {
            temp: c["temperature_2m"].as_f64()? as f32,
            neerslag_mm: c["precipitation"].as_f64()? as f32,
            wind_kmh: c["wind_speed_10m"].as_f64()? as f32,
            windstoten_kmh: c["wind_gusts_10m"].as_f64().unwrap_or(0.0) as f32,
            windrichting: c["wind_direction_10m"].as_f64()? as f32,
            code: c["weather_code"].as_u64()? as u8,
        })
    })();
    if let Some(w) = &w {
        db.query("UPSERT type::record('weercache', $k) CONTENT { weer: $w, tijd: time::now() }")
            .bind(("k", sleutel))
            .bind(("w", serde_json::to_value(w)?))
            .await?
            .check()?;
    }
    Ok(w)
}

/// Afstand in meters (equirectangulair; prima op deze afstanden).
fn afstand_m(a: (f64, f64), b: (f64, f64)) -> f64 {
    let x = (b.1 - a.1).to_radians() * ((a.0 + b.0) / 2.0).to_radians().cos();
    let y = (b.0 - a.0).to_radians();
    (x * x + y * y).sqrt() * 6_371_000.0
}

/// Melding bij een incident zetten: dichtbij in plaats en tijd een bestaande bundel → die; anders een nieuwe
/// (id van deze melding), en buren zonder bundel gaan mee. Daarna het aantal bijwerken.
async fn bundelen(db: &Db, id: &str, tijd: &str, l: &Locatie) -> Result<()> {
    let t = chrono::DateTime::parse_from_rfc3339(tijd)?.with_timezone(&chrono::Utc);
    let straal = if l.precisie == "hectometerpaal" { BUNDEL_M_SNELWEG } else { BUNDEL_M };
    let dlat = straal / 111_000.0;
    let dlon = straal / (111_000.0 * l.lat.to_radians().cos());
    let buren: Vec<Value> = db
        .query(
            "SELECT record::id(id) AS id, bundel, locatie.lat AS lat, locatie.lon AS lon FROM melding
             WHERE tijd > $van AND tijd < $tot
               AND locatie.lat > $la0 AND locatie.lat < $la1 AND locatie.lon > $lo0 AND locatie.lon < $lo1
               AND record::id(id) != $id AND incident NOT IN ['besteld', 'vws'] AND test != true",
        )
        // Grenzen als datetime binden: met `<datetime>$t ± …` gebruikt SurrealDB de index op `tijd` niet (zie db::ingest)
        .bind(("van", t - chrono::Duration::minutes(BUNDEL_MIN)))
        .bind(("tot", t + chrono::Duration::minutes(BUNDEL_MIN)))
        .bind(("la0", l.lat - dlat))
        .bind(("la1", l.lat + dlat))
        .bind(("lo0", l.lon - dlon))
        .bind(("lo1", l.lon + dlon))
        .bind(("id", id.to_string()))
        .await?
        .take(0)?;
    let buren: Vec<(String, Option<String>, f64)> = buren
        .iter()
        .filter_map(|b| {
            let d = afstand_m((l.lat, l.lon), (b["lat"].as_f64()?, b["lon"].as_f64()?));
            let id = b["id"].as_str()?.to_string();
            (d <= straal).then(|| (id, b["bundel"].as_str().map(String::from), d))
        })
        .collect();
    if buren.is_empty() {
        return Ok(());
    }
    let bundel = buren
        .iter()
        .filter_map(|b| b.1.clone().map(|bu| (bu, b.2)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or_else(|| id.to_string(), |b| b.0);
    let zonder: Vec<String> = buren.iter().filter(|b| b.1.is_none()).map(|b| b.0.clone()).chain([id.to_string()]).collect();
    db.query(
        "FOR $m IN $ids { UPDATE type::record('melding', $m) SET bundel = $b; };
         LET $n = count((SELECT id FROM melding WHERE bundel = $b));
         UPDATE melding SET bundel_n = $n WHERE bundel = $b;",
    )
    .bind(("ids", zonder))
    .bind(("b", bundel))
    .await?
    .check()?;
    Ok(())
}

/// Overgang 3 -> 4 raakt alleen meldingen zonder plek: die met een plek gaan direct naar 4. In porties: één UPDATE
/// Vóór de live queries aanroepen (zoals `db::aanvullen`): elke portie geeft anders 1000 notificaties en SurrealDB
/// sluit de WebSocket als de client die niet bijhoudt. Eén UPDATE over de hele tabel liet SurrealDB in een container
/// van 2 GB door de OOM-killer stoppen (lokaal, zonder limiet: "Memtable arena is full"); porties van 1000 lukken wel.
pub(crate) async fn overgang_v4(db: &Db) -> Result<usize> {
    let mut totaal = 0;
    loop {
        let n: Option<i64> = db
            .query(
                "LET $ids = (SELECT VALUE id FROM melding WHERE geo_v = 3 AND locatie != NONE LIMIT 1000);
                 UPDATE $ids SET geo_v = 4 RETURN NONE;
                 RETURN array::len($ids);",
            )
            .await?
            .check()?
            .take(2)?;
        match n.unwrap_or(0) {
            0 => return Ok(totaal),
            n => totaal += n as usize,
        }
        // Even ademen: SurrealKV schrijft zijn geheugentabel weg
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Achtergrondtaak: blijft lokaliseren; meldt de voortgang van de inhaalslag.
pub async fn lokaliseren(db: Db, uit: tokio::sync::mpsc::Sender<String>) {
    let mut totaal = 0usize;
    loop {
        match portie(&db, Some(&uit)).await {
            Ok(0) => {
                if totaal > 0 {
                    info!("geo: {totaal} meldingen gelokaliseerd, bij");
                    totaal = 0;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Ok(n) => {
                totaal += n;
                if totaal % 500 < PORTIE as usize {
                    debug!("geo: {totaal} gelokaliseerd");
                }
            }
            Err(e) => {
                warn!("geo: {e:#}");
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn termen_en_documenten() {
        assert!(matches!(zoekterm("B2 AMBU 17211 Kleiweg 3045PM Rotterdam ROTTDM bon 168931", None), Some(Zoek::Adres(_, Some(p))) if p == "Rotterdam"));
        assert_eq!(zoekterm("A2 Almkerk rit: 195460", None), Some(Zoek::Woonplaats("almkerk".into())));
        assert_eq!(zoekterm("Prio 3 A12 Li 7,8 SGRAVH Wegverkeer verkeersstremming", None), Some(Zoek::Hm("A12".into(), 78)));
        // Adres zonder plaats: plaats uit de meldkamercode
        assert_eq!(zoekterm("A1 Klaproosveld SGRAVH : 15115", None), Some(Zoek::Adres("Klaproosveld 's-gravenhage".into(), Some("'s-gravenhage".into()))));
        assert_eq!(zoekterm("TESTOPROEP MOB", None), None);
        // Plaatscode zonder regio in de tekst: met de opgeslagen regio (15 = Haaglanden) wel te vinden
        assert_eq!(zoekterm("A1 Klaproosveld SGRAVH", None), None);
        assert!(matches!(zoekterm("A1 Klaproosveld SGRAVH", Some(15)), Some(Zoek::Adres(_, Some(p))) if p == "'s-gravenhage"));
        let doc = json!({"type":"postcode","weergavenaam":"Kleiweg, 3045PM Rotterdam","centroide_ll":"POINT(4.46447891 51.94511663)",
            "woonplaatsnaam":"Rotterdam","gemeentenaam":"Rotterdam","provincienaam":"Zuid-Holland"});
        let l = naar_locatie(&doc, Some("Rotterdam")).unwrap();
        assert!((l.lat - 51.9451).abs() < 1e-3 && l.precies() && l.gemeente == "Rotterdam");
        assert!(naar_locatie(&doc, Some("Leiden")).is_none(), "andere woonplaats: weigeren");
        let w = json!({"type":"woonplaats","weergavenaam":"Almkerk, Altena, Noord-Brabant","centroide_ll":"POINT(4.97 51.77)","gemeentenaam":"Altena"});
        let l = naar_locatie(&w, Some("almkerk")).unwrap();
        assert_eq!((l.woonplaats.as_str(), l.precies()), ("Almkerk", false));
        let h = json!({"type":"hectometerpaal","weergavenaam":"Hectometerpaal A12-78","centroide_ll":"POINT(4.39418954 52.05552936)"});
        let l = naar_locatie(&h, None).unwrap();
        assert!(l.precies() && l.woonplaats.is_empty());
        assert!(Zoek::Adres("3045PM Rotterdam".into(), None).url().contains("q=3045PM%20Rotterdam"));
        assert!(Zoek::Hm("A12".into(), 78).url().contains("fq=wegnummer:A12&fq=hectometernummer:78"));
        let d = afstand_m((52.0, 5.0), (52.001, 5.0));
        assert!((d - 111.2).abs() < 1.0, "{d}");
    }
}
