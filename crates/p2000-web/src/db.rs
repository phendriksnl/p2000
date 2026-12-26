//! Opslag in SurrealDB: een aparte SurrealDB-server (`P2000WEB_DB`, bijv. `ws://192.0.2.20:8000`, gebruiker `p2000`
//! met rol EDITOR op namespace/database `p2000`).
//!
//! Tabellen:
//!   melding  één record per P2000-bericht; dezelfde tekst binnen `SAMENVOEG_VENSTER` (ook via andere
//!            nodes of andere capcodes) wordt samengevoegd: `nodes` en `capcodes` groeien mee. Een verminkte of
//!            afgekapte kopie met een gedeelde capcode ook (`samenvoegen.rs`); de beste tekst blijft staan.
//!   node     laatste status per P2000-node, record-sleutel = nodenaam.
//! De frontend krijgt wijzigingen via live queries op beide tabellen (zie `live`).

use std::collections::HashMap;

use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Duration, Utc};
use futures_util::StreamExt;
use p2000_model::api::{Actie, LiveEvent, Melding, NodeStatus, QueryUitkomst, Stats, Telling};
use p2000_model::Message;
use p2000_model::vraag::Vraag;
use p2000_model::zoek::Zoek;
use serde::Deserialize;
use serde_json::{json, Value};
use surrealdb::engine::any::Any;
use surrealdb::types::Action;
use surrealdb::method::QueryStream;
use surrealdb::{Notification, Surreal};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};

use crate::samenvoegen;

pub type Db = Surreal<Any>;

const SAMENVOEG_VENSTER: Duration = Duration::minutes(3);

const SCHEMA: &str = r#"
DEFINE TABLE IF NOT EXISTS melding SCHEMAFULL;
DEFINE FIELD IF NOT EXISTS tijd ON melding TYPE datetime;
DEFINE FIELD IF NOT EXISTS tekst ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS capcodes ON melding TYPE array<int>;
DEFINE FIELD IF NOT EXISTS discipline ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS prio ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS soort ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS nodes ON melding TYPE array<string>;
DEFINE FIELD IF NOT EXISTS rssi ON melding TYPE option<float>;
DEFINE FIELD IF NOT EXISTS postcode ON melding TYPE option<string>;
DEFINE FIELD IF NOT EXISTS plaats ON melding TYPE option<string>;
DEFINE FIELD IF NOT EXISTS beschadigd ON melding TYPE bool DEFAULT false;
DEFINE FIELD IF NOT EXISTS regio ON melding TYPE option<int>;
DEFINE FIELD IF NOT EXISTS test ON melding TYPE option<bool>;
DEFINE FIELD IF NOT EXISTS kenmerk_v ON melding TYPE option<int>;
DEFINE FIELD IF NOT EXISTS eenheden ON melding TYPE option<array<object>>;
DEFINE FIELD IF NOT EXISTS eenheden.*.capcode ON melding TYPE int;
DEFINE FIELD IF NOT EXISTS eenheden.*.discipline ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS eenheden.*.regio ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS eenheden.*.plaats ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS eenheden.*.omschrijving ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS eenheden.*.post ON melding TYPE option<object>;
DEFINE FIELD IF NOT EXISTS eenheden.*.post.plaats ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS eenheden.*.post.lat ON melding TYPE float;
DEFINE FIELD IF NOT EXISTS eenheden.*.post.lon ON melding TYPE float;
DEFINE FIELD IF NOT EXISTS incident ON melding TYPE option<string>;
DEFINE FIELD IF NOT EXISTS ziekenhuis ON melding TYPE option<string>;
DEFINE INDEX IF NOT EXISTS melding_incident ON melding FIELDS incident;
DEFINE FIELD IF NOT EXISTS bundel ON melding TYPE option<string>;
DEFINE FIELD IF NOT EXISTS bundel_n ON melding TYPE option<int>;
DEFINE INDEX IF NOT EXISTS melding_bundel ON melding FIELDS bundel;
DEFINE FIELD IF NOT EXISTS weer ON melding TYPE option<object>;
DEFINE FIELD IF NOT EXISTS weer.temp ON melding TYPE float;
DEFINE FIELD IF NOT EXISTS weer.neerslag_mm ON melding TYPE float;
DEFINE FIELD IF NOT EXISTS weer.wind_kmh ON melding TYPE float;
DEFINE FIELD IF NOT EXISTS weer.windstoten_kmh ON melding TYPE float;
DEFINE FIELD IF NOT EXISTS weer.windrichting ON melding TYPE float;
DEFINE FIELD IF NOT EXISTS weer.code ON melding TYPE int;
DEFINE TABLE IF NOT EXISTS weercache SCHEMALESS;
DEFINE FIELD IF NOT EXISTS geo_v ON melding TYPE option<int>;
DEFINE FIELD IF NOT EXISTS locatie ON melding TYPE option<object>;
DEFINE FIELD IF NOT EXISTS locatie.lat ON melding TYPE float;
DEFINE FIELD IF NOT EXISTS locatie.lon ON melding TYPE float;
DEFINE FIELD IF NOT EXISTS locatie.precisie ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS locatie.naam ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS locatie.woonplaats ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS locatie.gemeente ON melding TYPE string;
DEFINE FIELD IF NOT EXISTS locatie.provincie ON melding TYPE string;
DEFINE INDEX IF NOT EXISTS melding_geo_v ON melding FIELDS geo_v;
DEFINE TABLE IF NOT EXISTS geocache SCHEMALESS;
DEFINE INDEX IF NOT EXISTS melding_tijd ON melding FIELDS tijd;
DEFINE INDEX IF NOT EXISTS melding_kenmerk_v ON melding FIELDS kenmerk_v;
DEFINE INDEX IF NOT EXISTS melding_tekst ON melding FIELDS tekst;
DEFINE ANALYZER IF NOT EXISTS p2000_tri TOKENIZERS blank, class, punct FILTERS lowercase, ascii, ngram(3, 3);
DEFINE INDEX IF NOT EXISTS melding_tekst_fts ON melding FIELDS tekst FULLTEXT ANALYZER p2000_tri BM25;
DEFINE TABLE IF NOT EXISTS node SCHEMALESS;
DEFINE TABLE IF NOT EXISTS push SCHEMALESS;
DEFINE TABLE IF NOT EXISTS fcm SCHEMALESS;
"#;

/// Velden van een melding zoals de API ze teruggeeft (`id` zonder tabelnaam).
const VELDEN: &str =
    "record::id(id) AS id, tijd, tekst, capcodes, discipline, prio, soort, nodes, rssi, postcode, plaats, beschadigd, regio, test ?? false AS test, eenheden ?? [] AS eenheden, locatie, incident, ziekenhuis, bundel, bundel_n, weer";

/// Versie van de afgeleide kenmerken (`regio`, `test`). Ophogen als de heuristiek verandert: `aanvullen`
/// rekent dan alle meldingen opnieuw door.
const KENMERK_VERSIE: i64 = 8;

/// Afgeleide kenmerken, zoals ze bij een melding opgeslagen worden: eenheden (capcode.nl), regio (uit de tekst,
/// anders uit de capcodes; niet bij testoproepen) en test. `discipline` alleen als die nog onbekend was en de
/// capcodes hem wel weten.
fn kenmerken(tekst: &str, capcodes: &[u32], discipline: &str) -> Value {
    let eenheden = crate::capcodes::eenheden(capcodes);
    let test = p2000_model::is_test(tekst);
    let regio = p2000_model::regio::regio(tekst).or_else(|| (!test).then(|| crate::capcodes::regio(&eenheden)).flatten());
    let nieuwe_discipline = (discipline == "onbekend" && !test).then(|| crate::capcodes::discipline(&eenheden)).flatten();
    let incident = (!test).then(|| p2000_model::incident::soort(tekst)).flatten();
    let ziekenhuis = p2000_model::incident::ziekenhuis(tekst);
    let mut k = json!({ "regio": regio, "test": test, "eenheden": eenheden, "incident": incident, "ziekenhuis": ziekenhuis,
        "kenmerk_v": KENMERK_VERSIE });
    if let Some(d) = nieuwe_discipline {
        k["discipline"] = d.into();
    }
    zonder_null(k)
}

/// Verbinding met SurrealDB, database `database` in namespace `p2000`; met `login` (gebruiker,
/// wachtwoord) als database-gebruiker. Legt ook het schema vast.
pub async fn open(url: &str, database: &str, login: Option<(String, String)>) -> Result<Db> {
    let db = verbind(url, database, login).await?;
    db.query(SCHEMA).await?.check()?;
    info!("surrealdb open: {url}");
    Ok(db)
}

/// Verbinding zonder schema, voor de alleen-lezen gebruiker (rol VIEWER) van `/api/query` en `/api/tabel`.
pub async fn verbind(url: &str, database: &str, login: Option<(String, String)>) -> Result<Db> {
    let db = surrealdb::engine::any::connect(url).await.with_context(|| format!("surrealdb {url}"))?;
    if let Some((username, password)) = login {
        db.signin(surrealdb::opt::auth::Database {
            namespace: "p2000".into(),
            database: database.into(),
            username,
            password,
        })
        .await
        .context("surrealdb inloggen")?;
    }
    db.use_ns("p2000").use_db(database).await?;
    Ok(db)
}

/// `melding:abc` of `melding:⟨abc⟩` -> `abc`.
fn sleutel(id: &str) -> String {
    let k = id.split_once(':').map_or(id, |(_, k)| k);
    k.trim_matches(|c| c == '⟨' || c == '⟩' || c == '`').to_string()
}

fn naar_melding(mut v: Value) -> Result<Melding> {
    if let Some(id) = v.get("id").and_then(Value::as_str) {
        v["id"] = sleutel(id).into();
    }
    Ok(serde_json::from_value(v)?)
}

fn naar_node(mut v: Value) -> Result<NodeStatus> {
    if v.get("node").is_none() {
        if let Some(id) = v.get("id").and_then(Value::as_str) {
            v["node"] = sleutel(id).into();
        }
    }
    Ok(serde_json::from_value(v)?)
}

/// Laat `null`-velden weg: in SurrealDB is JSON-`null` `NULL`, terwijl `option<T>` `NONE` verwacht.
fn zonder_null(mut v: Value) -> Value {
    if let Value::Object(o) = &mut v {
        o.retain(|_, x| !x.is_null());
    }
    v
}

/// Slaat een bericht van een node op, of voegt het samen met een bestaande melding.
pub async fn ingest(db: &Db, m: &Message) -> Result<()> {
    let tekst = m.page.msg.trim();
    if tekst.is_empty() {
        return Ok(());
    }
    let tijd = DateTime::parse_from_rfc3339(&m.received_at)
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());

    let beschadigd = m.page.extra.get("damaged").and_then(Value::as_bool).unwrap_or(false);
    // Als datetime binden, niet als string met `<datetime>$x`: met een cast gebruikt SurrealDB 3 de index op `tijd`
    // niet als bereik (volledige scan; 3,7 s tegen 2 ms per ingest bij 200 000 meldingen, gemeten 26-12-2026).
    let van = tijd - SAMENVOEG_VENSTER;
    let tot = tijd + SAMENVOEG_VENSTER;
    const VELDEN: &str = "record::id(id) AS id, tekst, beschadigd, capcodes, nodes, rssi, discipline";
    let mut res = db
        .query(format!(
            "SELECT {VELDEN} FROM melding WHERE tekst = $tekst AND tijd > $van AND tijd < $tot LIMIT 1"
        ))
        .bind(("tekst", tekst.to_string()))
        .bind(("van", van))
        .bind(("tot", tot))
        .await?;
    let mut bestaand: Vec<Value> = res.take(0)?;
    if bestaand.is_empty() && !m.page.capcodes.is_empty() {
        // Verminkte of afgekapte kopie van hetzelfde bericht (zelfde venster, gedeelde capcode), zie samenvoegen.rs
        let kandidaten: Vec<Value> = db
            .query(format!(
                "SELECT {VELDEN}, math::abs(time::unix(tijd) - time::unix($t)) AS dt FROM melding WHERE tijd > $van AND tijd < $tot AND capcodes CONTAINSANY $caps LIMIT 20"
            ))
            .bind(("van", van))
            .bind(("tot", tot))
            .bind(("caps", m.page.capcodes.clone()))
            .bind(("t", tijd))
            .await?
            .take(0)?;
        // Dichtstbijzijnde kopie; binnen een paar seconden (zelfde frame) geldt de ruimere regel voor verminkte tekst
        let mut passend: Vec<(i64, Value)> = kandidaten
            .into_iter()
            .filter_map(|k| {
                let kb = k["beschadigd"].as_bool().unwrap_or(false);
                let kt = k["tekst"].as_str().unwrap_or_default();
                let dt = k["dt"].as_i64().unwrap_or(i64::MAX);
                let zelfde = if dt <= samenvoegen::NABIJ_SECONDEN {
                    samenvoegen::zelfde_uitzending(kt, kb, tekst, beschadigd)
                } else {
                    samenvoegen::zelfde_bericht(kt, kb, tekst, beschadigd)
                };
                zelfde.then_some((dt, k))
            })
            .collect();
        passend.sort_by_key(|(dt, _)| *dt);
        bestaand = passend.into_iter().take(1).map(|(_, mut k)| {
            if let Some(o) = k.as_object_mut() {
                o.remove("dt");
            }
            k
        }).collect();
    }

    if let Some(b) = bestaand.into_iter().next() {
        #[derive(Deserialize)]
        struct B {
            id: String,
            tekst: String,
            #[serde(default)]
            beschadigd: Option<bool>,
            capcodes: Vec<u32>,
            nodes: Vec<String>,
            rssi: Option<f32>,
            discipline: String,
        }
        let mut b: B = serde_json::from_value(b)?;
        let mut gewijzigd = false;
        for c in &m.page.capcodes {
            if !b.capcodes.contains(c) {
                b.capcodes.push(*c);
                gewijzigd = true;
            }
        }
        if !b.nodes.contains(&m.node) {
            b.nodes.push(m.node.clone());
            gewijzigd = true;
        }
        if let Some(r) = m.page.rssi {
            if b.rssi.is_none_or(|o| r > o) {
                b.rssi = Some(r);
                gewijzigd = true;
            }
        }
        // Schonere of vollediger kopie: die tekst houden (en de plek opnieuw laten zoeken)
        let betere_tekst = b.tekst != tekst && samenvoegen::nieuw_beter(&b.tekst, b.beschadigd.unwrap_or(false), tekst, beschadigd);
        if gewijzigd || betere_tekst {
            debug!("samenvoegen in melding:{}", b.id);
            let t = if betere_tekst { tekst } else { b.tekst.as_str() };
            // Meer capcodes = misschien meer eenheden, regio of discipline
            let mut k = kenmerken(t, &b.capcodes, &b.discipline);
            k["capcodes"] = json!(b.capcodes);
            k["nodes"] = json!(b.nodes);
            k["rssi"] = json!(b.rssi);
            if betere_tekst {
                let (postcode, plaats) = p2000_model::api::postcode_plaats(t).map_or((None, None), |(p, pl)| (Some(p), pl));
                k["tekst"] = t.into();
                k["beschadigd"] = beschadigd.into();
                k["postcode"] = json!(postcode);
                k["plaats"] = json!(plaats);
            }
            let sql = if betere_tekst {
                "UPDATE type::record('melding', $id) MERGE $m; UPDATE type::record('melding', $id) SET geo_v = NONE"
            } else {
                "UPDATE type::record('melding', $id) MERGE $m"
            };
            db.query(sql).bind(("id", b.id)).bind(("m", zonder_null(k))).await?.check()?;
        }
        return Ok(());
    }

    let (postcode, plaats) = match p2000_model::api::postcode_plaats(tekst) {
        Some((p, pl)) => (Some(p), pl),
        None => (None, None),
    };
    db.query("CREATE melding CONTENT object::extend(object::extend($m, $k), { tijd: <datetime>$tijd })")
        .bind(("tijd", tijd.to_rfc3339()))
        .bind(("k", kenmerken(tekst, &m.page.capcodes, &m.discipline)))
        .bind((
            "m",
            zonder_null(json!({
                "tekst": tekst,
                "capcodes": m.page.capcodes,
                "discipline": m.discipline,
                "prio": m.prio.as_str(),
                "soort": m.page.kind,
                "nodes": [m.node],
                "rssi": m.page.rssi,
                "postcode": postcode,
                "plaats": plaats,
                "beschadigd": beschadigd,
            })),
        ))
        .await?
        .check()?;
    Ok(())
}

/// Status zoals `p2000coremp135` die op `p2000/<node>/status` publiceert.
pub async fn node_status(db: &Db, v: &Value) -> Result<()> {
    let node = v.get("node").and_then(Value::as_str).ok_or_else(|| anyhow!("status zonder node"))?;
    let s = NodeStatus {
        node: node.to_string(),
        serial_connected: v["serial_connected"].as_bool().unwrap_or(false),
        messages_total: v["messages_total"].as_u64().unwrap_or(0),
        zenoh_peers: v["zenoh_peers"].as_u64().unwrap_or(0),
        updated_at: v["updated_at"].as_str().unwrap_or_default().to_string(),
        vbat: v["decoder"]["vbat"].as_f64().map(|f| f as f32),
        rssi: v["last_sync"]["rssi"].as_f64().map(|f| f as f32),
    };
    db.query("UPSERT type::record('node', $node) CONTENT $s")
        .bind(("node", node.to_string()))
        .bind(("s", zonder_null(serde_json::to_value(&s)?)))
        .await?
        .check()?;
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
pub struct Filter {
    pub limit: Option<u32>,
    /// Alleen meldingen ouder dan dit tijdstip (RFC 3339), voor paginering.
    pub voor: Option<String>,
    /// Alleen meldingen vanaf dit tijdstip (RFC 3339), bijv. het begin van een dag (replay).
    pub na: Option<String>,
    pub zoek: Option<String>,
    /// Komma-gescheiden, bijv. `ambulance,brandweer`.
    pub discipline: Option<String>,
    /// Komma-gescheiden, bijv. `high,medium`.
    pub prio: Option<String>,
    pub capcode: Option<u32>,
    /// Komma-gescheiden regionummers, bijv. `2,11`.
    pub regio: Option<String>,
    /// `false`: testoproepen weglaten.
    pub test: Option<bool>,
    /// Komma-gescheiden soorten incident, bijv. `woningbrand,reanimatie`.
    pub incident: Option<String>,
    /// Filter uit de query builder (`p2000_model::vraag::Vraag::naar_url`); komt bovenop de andere filters.
    pub q: Option<String>,
}

impl Filter {
    fn regios(&self) -> Option<Vec<i64>> {
        let v: Vec<i64> = lijst(&self.regio)?.iter().filter_map(|r| r.parse().ok()).collect();
        Some(v)
    }
}

fn lijst(s: &Option<String>) -> Option<Vec<String>> {
    let v: Vec<String> =
        s.as_deref()?.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect();
    (!v.is_empty()).then_some(v)
}

/// Tijdstip uit een filter (RFC 3339 of alleen een datum), als datetime om te binden (zie `ingest`: geen cast).
fn tijdstip(s: &str) -> Result<DateTime<Utc>> {
    if let Ok(t) = DateTime::parse_from_rfc3339(s.trim()) {
        return Ok(t.with_timezone(&Utc));
    }
    let d = chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").map_err(|_| anyhow!("ongeldig tijdstip {s:?}"))?;
    Ok(d.and_hms_opt(0, 0, 0).unwrap_or_default().and_utc())
}

pub async fn meldingen(db: &Db, f: &Filter) -> Result<Vec<Melding>> {
    let mut waar = vec!["true".to_string()];
    let voor = f.voor.as_deref().map(tijdstip).transpose()?;
    let na = f.na.as_deref().map(tijdstip).transpose()?;
    if voor.is_some() {
        waar.push("tijd < $voor".into());
    }
    if na.is_some() {
        waar.push("tijd >= $na".into());
    }
    // Zoekexpressie (EN/OF/NIET, haakjes; zie `p2000_model::zoek`): trigrams via `melding_tekst_fts` met
    // `string::contains` als exacte nafilter; elke term wordt een eigen parameter $z0, $z1, …
    let mut termen: Vec<String> = Vec::new();
    let mut fts_n = 0;
    if let Some(z) = f.zoek.as_deref().and_then(Zoek::parse) {
        waar.push(z.sql_fts(
            &mut |t| {
                termen.push(t.to_string());
                format!("$z{}", termen.len() - 1)
            },
            &mut fts_n,
        ));
    }
    // Builder-filter: waarden als $b0, $b1, … (alleen bekende velden/operatoren, zie vraag.rs)
    let mut bwaarden: Vec<Value> = Vec::new();
    if let Some(q) = f.q.as_deref().filter(|q| !q.trim().is_empty()) {
        let v = Vraag::van_url(q).map_err(|e| anyhow!(e))?;
        waar.push(v.waar(&mut |w| {
            bwaarden.push(w);
            format!("$b{}", bwaarden.len() - 1)
        }).map_err(|e| anyhow!(e))?);
    }
    if lijst(&f.discipline).is_some() {
        waar.push("discipline IN $discipline".into());
    }
    if lijst(&f.prio).is_some() {
        waar.push("prio IN $prio".into());
    }
    if f.capcode.is_some() {
        waar.push("capcodes CONTAINS $capcode".into());
    }
    if f.regios().is_some() {
        waar.push("regio IN $regio".into());
    }
    if f.test == Some(false) {
        waar.push("test != true".into());
    }
    if lijst(&f.incident).is_some() {
        waar.push("incident IN $incident".into());
    }
    let sql = format!(
        "SELECT {VELDEN} FROM melding WHERE {} ORDER BY tijd DESC LIMIT $limit",
        waar.join(" AND ")
    );
    let mut q = db.query(sql);
    for (i, t) in termen.into_iter().enumerate() {
        q = q.bind((format!("z{i}"), t));
    }
    for (i, w) in bwaarden.into_iter().enumerate() {
        q = q.bind((format!("b{i}"), w));
    }
    let mut res = q
        .bind(("limit", f.limit.unwrap_or(200).min(1000) as i64))
        .bind(("voor", voor.unwrap_or_default()))
        .bind(("na", na.unwrap_or_default()))
        .bind(("discipline", lijst(&f.discipline).unwrap_or_default()))
        .bind(("prio", lijst(&f.prio).unwrap_or_default()))
        .bind(("capcode", f.capcode.unwrap_or(0) as i64))
        .bind(("regio", f.regios().unwrap_or_default()))
        .bind(("incident", lijst(&f.incident).unwrap_or_default()))
        .await?;
    let rows: Vec<Value> = res.take(0)?;
    rows.into_iter().map(naar_melding).collect()
}

/// Eén melding op id (voor de deelpagina en de diep-link vanuit de app).
pub async fn melding(db: &Db, id: &str) -> Result<Option<Melding>> {
    let rows: Vec<Value> =
        db.query(format!("SELECT {VELDEN} FROM type::record('melding', $id)")).bind(("id", id.to_string())).await?.take(0)?;
    rows.into_iter().next().map(naar_melding).transpose()
}

/// Alle meldingen van één incident, oudste eerst.
pub async fn bundel(db: &Db, id: &str) -> Result<Vec<Melding>> {
    let rows: Vec<Value> =
        db.query(format!("SELECT {VELDEN} FROM melding WHERE bundel = $b ORDER BY tijd LIMIT 200")).bind(("b", id.to_string())).await?.take(0)?;
    rows.into_iter().map(naar_melding).collect()
}

/// Lopende incidenten: meldingen met activiteit in de laatste `minuten` minuten, gegroepeerd per bundel
/// (ongebundelde meldingen tellen als een eigen incident), nieuwste activiteit eerst.
pub async fn lopend(db: &Db, minuten: u32) -> Result<Vec<p2000_model::api::Inzet>> {
    let minuten = minuten.clamp(1, 180);
    let rows: Vec<Value> = db
        .query(format!("SELECT {VELDEN} FROM melding WHERE tijd > time::now() - <duration>$d AND test != true ORDER BY tijd DESC LIMIT 400"))
        .bind(("d", format!("{minuten}m")))
        .await?
        .take(0)?;
    let meldingen: Vec<Melding> = rows.into_iter().map(naar_melding).collect::<Result<_>>()?;
    Ok(groepeer_inzetten(meldingen))
}

/// Groepeert meldingen (nieuwste eerst) tot incidenten. De eerst geziene melding per groep is de nieuwste
/// en wordt `laatste`. `groot` = veel eenheden, meerdere disciplines of veel meldingen.
fn groepeer_inzetten(meldingen: Vec<Melding>) -> Vec<p2000_model::api::Inzet> {
    use p2000_model::api::Inzet;
    let mut inzetten: Vec<Inzet> = Vec::new();
    // Per groep de verzamelde capcodes en disciplines (zelfde volgorde als `inzetten`).
    let mut caps: Vec<std::collections::BTreeSet<u32>> = Vec::new();
    let mut disc: Vec<std::collections::BTreeSet<String>> = Vec::new();
    for m in meldingen {
        let sleutel = m.bundel.clone().unwrap_or_else(|| m.id.clone());
        let discipline_van = |m: &Melding| {
            let mut d: std::collections::BTreeSet<String> =
                m.eenheden.iter().map(|e| e.discipline.clone()).filter(|d| !d.is_empty()).collect();
            if m.discipline != "onbekend" && !m.discipline.is_empty() {
                d.insert(m.discipline.clone());
            }
            d
        };
        if let Some(i) = inzetten.iter().position(|z| z.id == sleutel) {
            inzetten[i].meldingen_n += 1;
            if m.tijd < inzetten[i].begin {
                inzetten[i].begin = m.tijd.clone();
            }
            caps[i].extend(m.capcodes.iter().copied());
            disc[i].extend(discipline_van(&m));
        } else {
            caps.push(m.capcodes.iter().copied().collect());
            disc.push(discipline_van(&m));
            inzetten.push(Inzet {
                id: sleutel,
                begin: m.tijd.clone(),
                meldingen_n: 1,
                capcodes_n: 0,
                disciplines: Vec::new(),
                groot: false,
                laatste: m,
            });
        }
    }
    for (i, z) in inzetten.iter_mut().enumerate() {
        z.capcodes_n = caps[i].len() as u32;
        z.disciplines = disc[i].iter().cloned().collect();
        z.groot = z.capcodes_n >= 8 || z.disciplines.len() >= 3 || z.meldingen_n >= 6;
    }
    inzetten
}

pub async fn nodes(db: &Db) -> Result<Vec<NodeStatus>> {
    let rows: Vec<Value> = db.query("SELECT * FROM node ORDER BY node").await?.take(0)?;
    rows.into_iter().map(naar_node).collect()
}

/// Tellingen van één klokuur (UTC), de bouwsteen van `/api/stats`.
#[derive(Default, Clone)]
struct Uur {
    totaal: u64,
    discipline: HashMap<String, u64>,
    prio: HashMap<String, u64>,
    /// Zonder testoproepen (zoals de grafieken per regio, soort en dag×uur).
    regio: HashMap<String, u64>,
    incident: HashMap<String, u64>,
    zonder_test: u64,
}

/// Cache van `Uur` per uurnummer (unix-tijd / 3600). Eén telling over 31 dagen las elke keer ~107k meldingen per
/// GROUP BY (6x, ~115 s, dec 2026); nu leest alleen een ontbrekend of verlopen uur de meldingen, één keer voor alle
/// tellingen. De laatste uren verlopen na een minuut (samenvoegen, bundelen), oudere na een dag (latere plaatsbepaling
/// kan de regio nog veranderen), maximaal `MAX_VERLOPEN` per opvraging zodat niemand lang wacht.
#[derive(Default)]
pub struct StatsCache(tokio::sync::Mutex<HashMap<i64, (Uur, std::time::Instant)>>);

const MAX_VERLOPEN: usize = 48;

/// Aantal uren per DB-query (ca. 3.500 meldingen), zodat een koude cache de gedeelde WebSocket naar SurrealDB
/// niet verzadigt met 100k+ rijen in één antwoord.
const STATS_STAP_UREN: i64 = 24;

pub async fn stats(db: &Db, cache: &StatsCache, uren: u32) -> Result<Stats> {
    use std::time::Duration as D;
    let uren = uren.clamp(1, 24 * 31);
    let nu = Utc::now().timestamp().div_euclid(3600);
    let eerste = nu - uren as i64 + 1;
    let nodig: Vec<i64> = {
        let mut c = cache.0.lock().await;
        c.retain(|h, _| *h > nu - 24 * 32);
        let mut verlopen = 0;
        (eerste..=nu)
            .filter(|h| match c.get(h) {
                None => true,
                Some((_, t)) if *h >= nu - 2 => t.elapsed() > D::from_secs(60),
                Some((_, t)) => {
                    t.elapsed() > D::from_secs(24 * 3600) && {
                        verlopen += 1;
                        verlopen <= MAX_VERLOPEN
                    }
                }
            })
            .collect()
    };
    // Aaneengesloten reeksen uren, opgeknipt in porties van hooguit `STATS_STAP_UREN` (mutex niet vasthouden!)
    let mut reeksen: Vec<(i64, i64)> = Vec::new();
    for h in nodig {
        match reeksen.last_mut() {
            Some(r) if r.1 + 1 == h && (r.1 - r.0 + 1) < STATS_STAP_UREN => r.1 = h,
            _ => reeksen.push((h, h)),
        }
    }
    for (a, b) in reeksen {
        let van = DateTime::from_timestamp(a * 3600, 0).ok_or_else(|| anyhow!("tijd {a}"))?;
        let tot = DateTime::from_timestamp((b + 1) * 3600, 0).ok_or_else(|| anyhow!("tijd {b}"))?;
        // Als datetime binden (zie `ingest`), anders geen index op `tijd`
        let rijen: Vec<Value> = db
            .query("SELECT time::unix(tijd) AS t, discipline, prio, regio, incident, test FROM melding WHERE tijd >= $van AND tijd < $tot")
            .bind(("van", van))
            .bind(("tot", tot))
            .await?
            .take(0)?;
        let mut uren_map: HashMap<i64, Uur> = (a..=b).map(|h| (h, Uur::default())).collect();
        for r in &rijen {
            let Some(u) = r["t"].as_i64().and_then(|t| uren_map.get_mut(&t.div_euclid(3600))) else { continue };
            u.totaal += 1;
            let tel = |m: &mut HashMap<String, u64>, k: &str| *m.entry(k.to_string()).or_default() += 1;
            if let Some(d) = r["discipline"].as_str() {
                tel(&mut u.discipline, d);
            }
            if let Some(p) = r["prio"].as_str() {
                tel(&mut u.prio, p);
            }
            if r["test"].as_bool() == Some(true) {
                continue;
            }
            u.zonder_test += 1;
            match &r["regio"] {
                Value::Number(n) => tel(&mut u.regio, &n.to_string()),
                Value::String(s) => tel(&mut u.regio, s),
                _ => {}
            }
            if let Some(i) = r["incident"].as_str() {
                tel(&mut u.incident, i);
            }
        }
        let t = std::time::Instant::now();
        let mut c = cache.0.lock().await;
        c.extend(uren_map.into_iter().map(|(h, u)| (h, (u, t))));
    }
    // Optellen
    let c = cache.0.lock().await;
    let mut som = Uur::default();
    let mut per_uur = Vec::new();
    let mut per_dag_uur = vec![0u32; 168];
    for h in eerste..=nu {
        let Some((u, _)) = c.get(&h) else { continue };
        let begin = DateTime::from_timestamp(h * 3600, 0).unwrap_or_default();
        if u.totaal > 0 {
            per_uur.push(Telling { sleutel: begin.format("%Y-%m-%dT%H").to_string(), aantal: u.totaal });
        }
        use chrono::{Datelike, Timelike};
        per_dag_uur[begin.weekday().num_days_from_monday() as usize * 24 + begin.hour() as usize] += u.zonder_test as u32;
        som.totaal += u.totaal;
        for (doel, bron) in [(&mut som.discipline, &u.discipline), (&mut som.prio, &u.prio), (&mut som.regio, &u.regio), (&mut som.incident, &u.incident)] {
            for (k, n) in bron {
                *doel.entry(k.clone()).or_default() += n;
            }
        }
    }
    drop(c);
    // Meeste eerst (prio: op sleutel)
    let lijst = |m: HashMap<String, u64>| {
        let mut v: Vec<Telling> = m.into_iter().map(|(sleutel, aantal)| Telling { sleutel, aantal }).collect();
        v.sort_by(|a, b| b.aantal.cmp(&a.aantal).then_with(|| a.sleutel.cmp(&b.sleutel)));
        v
    };
    let mut per_prio = lijst(som.prio);
    per_prio.sort_by(|a, b| a.sleutel.cmp(&b.sleutel));
    Ok(Stats {
        uren,
        totaal: som.totaal,
        per_discipline: lijst(som.discipline),
        per_prio,
        per_uur,
        per_regio: lijst(som.regio),
        per_incident: lijst(som.incident),
        per_dag_uur,
    })
}

/// Rekent `regio`/`test` uit voor meldingen van vóór deze versie (of zonder), in porties; geeft het aantal terug.
pub async fn aanvullen(db: &Db) -> Result<usize> {
    let mut totaal = 0;
    loop {
        let rijen: Vec<Value> = db
            .query("SELECT record::id(id) AS id, tekst, capcodes, discipline, locatie FROM melding WHERE kenmerk_v = NONE OR kenmerk_v < $v LIMIT 500")
            .bind(("v", KENMERK_VERSIE))
            .await?
            .take(0)?;
        if rijen.is_empty() {
            return Ok(totaal);
        }
        let updates: Vec<Value> = rijen
            .iter()
            .filter_map(|r| {
                let caps: Vec<u32> = serde_json::from_value(r["capcodes"].clone()).unwrap_or_default();
                let mut k = kenmerken(r["tekst"].as_str()?, &caps, r["discipline"].as_str().unwrap_or_default());
                // Regio op de plek zelf (geo.rs) gaat voor
                let loc: Option<p2000_model::api::Locatie> = serde_json::from_value(r["locatie"].clone()).ok();
                if let Some(rg) = loc.filter(|l| l.precies()).and_then(|l| p2000_model::grenzen::regio_op(l.lat, l.lon)) {
                    k["regio"] = rg.into();
                }
                Some(json!({ "id": r["id"].as_str()?, "k": k }))
            })
            .collect();
        totaal += updates.len();
        db.query("FOR $u IN $updates { UPDATE type::record('melding', $u.id) MERGE $u.k; }")
            .bind(("updates", updates))
            .await?
            .check()?;
    }
}

/// Verwijdert meldingen ouder dan `dagen`.
pub async fn opruimen(db: &Db, dagen: u32) -> Result<()> {
    db.query("DELETE melding WHERE tijd < time::now() - <duration>$d")
        .bind(("d", format!("{dagen}d")))
        .await?
        .check()?;
    Ok(())
}

/// Maximaal aantal elementen per resultaat van `/api/query`, zodat de browser niet vastloopt.
const MAX_RIJEN: usize = 2000;

/// Voert vrije SurrealQL uit (bedoeld voor de alleen-lezen gebruiker); één uitkomst per statement.
pub async fn vrije_query(db: &Db, sql: String) -> Result<Vec<QueryUitkomst>> {
    let mut res = db.query(sql).await?;
    let mut uit = Vec::new();
    for i in 0..res.num_statements() {
        uit.push(match res.take::<surrealdb::types::Value>(i) {
            Ok(v) => {
                let mut v = v.into_json_value();
                if let Value::Array(a) = &mut v {
                    a.truncate(MAX_RIJEN);
                }
                QueryUitkomst::Ok(v)
            }
            Err(e) => QueryUitkomst::Fout(e.to_string()),
        });
    }
    Ok(uit)
}

/// Query builder: voert een `Vraag` uit (als alleen-lezen gebruiker) en geeft de rijen als JSON.
pub async fn builder(db: &Db, v: &Vraag) -> Result<Vec<Value>> {
    let mut waarden: Vec<Value> = Vec::new();
    let sql = v
        .sql(&mut |w| {
            waarden.push(w);
            format!("$b{}", waarden.len() - 1)
        })
        .map_err(|e| anyhow!(e))?;
    let mut q = db.query(sql);
    for (i, w) in waarden.into_iter().enumerate() {
        q = q.bind((format!("b{i}"), w));
    }
    let v: surrealdb::types::Value = q.await?.take(0)?;
    Ok(match v.into_json_value() {
        Value::Array(a) => a,
        Value::Null => Vec::new(),
        v => vec![v],
    })
}

/// `waar` als SurrealQL-voorwaarde; leeg = alles.
fn voorwaarde(waar: &str) -> String {
    let w = waar.trim().trim_end_matches(';');
    if w.is_empty() { "true".into() } else { format!("({w})") }
}

/// Beginstand van de tabel: de nieuwste `limit` meldingen die aan `waar` voldoen.
pub async fn tabel_rijen(db: &Db, waar: &str, limit: u32) -> Result<Vec<Melding>> {
    let sql = format!("SELECT {VELDEN} FROM melding WHERE {} ORDER BY tijd DESC LIMIT {limit}", voorwaarde(waar));
    let mut res = db.query(sql).await?;
    let rows: Vec<Value> = res.take(0)?;
    rows.into_iter().map(naar_melding).collect()
}

/// Eigen `LIVE SELECT` op `melding` met voorwaarde `waar`. Droppen van de stroom stopt de live query.
pub async fn tabel_live(db: &Db, waar: &str) -> Result<QueryStream<surrealdb::types::Value>> {
    let mut res = db.query(format!("LIVE SELECT * FROM melding WHERE {}", voorwaarde(waar))).await?;
    Ok(res.stream::<surrealdb::types::Value>(0)?)
}

/// Notificatie van een live query als `LiveEvent`.
pub fn naar_event(n: Notification<surrealdb::types::Value>) -> Option<LiveEvent> {
    let actie = actie(n.action)?;
    match naar_melding(n.data.into_json_value()) {
        Ok(melding) => Some(LiveEvent::Melding { actie, melding }),
        Err(e) => {
            warn!("live melding: {e}");
            None
        }
    }
}

fn actie(a: Action) -> Option<Actie> {
    match a {
        Action::Create => Some(Actie::Nieuw),
        Action::Update => Some(Actie::Bijgewerkt),
        Action::Delete => Some(Actie::Verwijderd),
        _ => None,
    }
}

/// Live queries op `melding` en `node`; elke wijziging gaat als JSON-`LiveEvent` naar `tx`
/// (en zo naar alle WebSocket-clients). Herstart de live query als de stroom eindigt.
pub async fn live(db: Db, tx: broadcast::Sender<std::sync::Arc<str>>) {
    loop {
        let meldingen = db.select::<Vec<Value>>("melding").live().await;
        let nodes = db.select::<Vec<Value>>("node").live().await;
        let (mut meldingen, mut nodes) = match (meldingen, nodes) {
            (Ok(m), Ok(n)) => (m, n),
            (Err(e), _) | (_, Err(e)) => {
                warn!("live query: {e}");
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                continue;
            }
        };
        info!("live queries actief");
        loop {
            let ev = tokio::select! {
                n = meldingen.next() => match n {
                    Some(Ok(n)) => actie(n.action).and_then(|actie| match naar_melding(n.data) {
                        Ok(melding) => Some(LiveEvent::Melding { actie, melding }),
                        Err(e) => { warn!("live melding: {e}"); None }
                    }),
                    Some(Err(e)) => { warn!("live melding: {e}"); None }
                    None => break,
                },
                n = nodes.next() => match n {
                    Some(Ok(n)) if n.action != Action::Delete => match naar_node(n.data) {
                        Ok(status) => Some(LiveEvent::Node { status }),
                        Err(e) => { warn!("live node: {e}"); None }
                    },
                    Some(Ok(_)) => None,
                    Some(Err(e)) => { warn!("live node: {e}"); None }
                    None => break,
                },
            };
            if let Some(ev) = ev {
                if let Ok(s) = serde_json::to_string(&ev) {
                    // Geen ontvangers is geen fout
                    let _ = tx.send(std::sync::Arc::<str>::from(s));
                }
            }
        }
        warn!("live query beëindigd, opnieuw starten");
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p2000_model::{Page, Prio};

    fn bericht(node: &str, tijd: &str, msg: &str, capcodes: Vec<u32>, rssi: f32) -> Message {
        let mut page: Page = serde_json::from_value(json!({"v":1,"type":"alpha","msg":msg})).unwrap();
        page.capcodes = capcodes;
        page.rssi = Some(rssi);
        let (d, prio) = p2000_model::classify(msg);
        Message { node: node.into(), received_at: tijd.into(), discipline: d.into(), prio, page }
    }

    fn mld(id: &str, tijd: &str, disc: &str, bundel: Option<&str>, capcodes: Vec<u32>, eenheid_disc: &[&str]) -> Melding {
        let eenheden: Vec<_> = eenheid_disc
            .iter()
            .enumerate()
            .map(|(i, d)| serde_json::json!({ "capcode": 1000 + i as u32, "discipline": d }))
            .collect();
        serde_json::from_value(json!({
            "id": id, "tijd": tijd, "tekst": "x", "capcodes": capcodes, "discipline": disc,
            "prio": "high", "bundel": bundel, "eenheden": eenheden,
        }))
        .unwrap()
    }

    #[test]
    fn inzetten_groeperen() {
        // Twee meldingen in bundel b1 (verschillende capcodes, twee disciplines) + een losse melding
        let m = vec![
            mld("melding:c", "2026-11-06T12:05:00Z", "brandweer", Some("b1"), vec![1, 2], &["brandweer"]),
            mld("melding:b", "2026-11-06T12:03:00Z", "ambulance", Some("b1"), vec![3], &["ambulance"]),
            mld("melding:a", "2026-11-06T12:04:00Z", "politie", None, vec![9], &["politie"]),
        ];
        let inz = groepeer_inzetten(m);
        assert_eq!(inz.len(), 2);
        let b1 = inz.iter().find(|z| z.id == "b1").unwrap();
        assert_eq!(b1.meldingen_n, 2);
        assert_eq!(b1.capcodes_n, 3); // 1,2,3
        assert_eq!(b1.laatste.id, "melding:c"); // nieuwste is representatief
        assert_eq!(b1.begin, "2026-11-06T12:03:00Z"); // vroegste
        assert_eq!(b1.disciplines, vec!["ambulance".to_string(), "brandweer".to_string()]);
        // Losse melding is een eigen incident op zijn eigen id
        assert!(inz.iter().any(|z| z.id == "melding:a" && z.meldingen_n == 1));
    }

    /// Draait tegen een echte server in een tijdelijke database `p2000/test_<pid>`, als root:
    ///   P2000WEB_TEST_DB=ws://192.0.2.20:8000 P2000WEB_TEST_ROOT_PASS=... cargo test -p p2000-web
    #[tokio::test]
    async fn opslaan_samenvoegen_zoeken() -> Result<()> {
        let (Ok(url), Ok(pass)) = (std::env::var("P2000WEB_TEST_DB"), std::env::var("P2000WEB_TEST_ROOT_PASS")) else {
            eprintln!("overgeslagen: P2000WEB_TEST_DB / P2000WEB_TEST_ROOT_PASS niet gezet");
            return Ok(());
        };
        let naam = format!("test_{}", std::process::id());
        let db = surrealdb::engine::any::connect(url).await?;
        db.signin(surrealdb::opt::auth::Root { username: "root".into(), password: pass }).await?;
        db.use_ns("p2000").use_db(&naam).await?;
        db.query(SCHEMA).await?.check()?;
        let r = test_inhoud(&db).await;
        db.query(format!("REMOVE DATABASE {naam}")).await?.check()?;
        r
    }

    async fn test_inhoud(db: &Db) -> Result<()> {
        let db = db.clone();
        let (tx, mut rx) = broadcast::channel(16);
        tokio::spawn(live(db.clone(), tx));
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;

        let tekst = "A2 (DIA: ja) AMBU 17110 Piet Mondriaanpad 3202EZ Spijkenisse SPIJKN bon 167467";
        ingest(&db, &bericht("core", "2026-10-30T10:00:00+01:00", tekst, vec![1420010], -105.0)).await?;
        // zelfde bericht via een tweede node en extra capcode: samenvoegen
        ingest(&db, &bericht("zolder", "2026-10-30T10:00:02+01:00", tekst, vec![1420999], -98.5)).await?;
        // nogmaals hetzelfde (backfill uit history): geen wijziging
        ingest(&db, &bericht("core", "2026-10-30T10:00:00+01:00", tekst, vec![1420010], -105.0)).await?;
        ingest(&db, &bericht("core", "2026-10-30T10:05:00+01:00", "P 1 BDH-01 Gebouwbrand Dorpsstraat Ergens", vec![1520039], -104.0)).await?;

        let alle = meldingen(&db, &Filter::default()).await?;
        assert_eq!(alle.len(), 2);
        let m = &alle[1];
        assert_eq!(m.tekst, tekst);
        assert_eq!(m.capcodes, vec![1420010, 1420999]);
        assert_eq!(m.nodes, vec!["core", "zolder"]);
        assert_eq!(m.rssi, Some(-98.5));
        assert_eq!(m.prio, Prio::Medium);
        assert_eq!(m.postcode.as_deref(), Some("3202EZ"));
        assert_eq!(m.plaats.as_deref(), Some("Spijkenisse"));
        assert_eq!(alle[0].discipline, "brandweer");

        let f = Filter { zoek: Some("gebouwBRAND".into()), ..Default::default() };
        assert_eq!(meldingen(&db, &f).await?.len(), 1);
        let f = Filter { discipline: Some("ambulance,politie".into()), prio: Some("medium".into()), ..Default::default() };
        assert_eq!(meldingen(&db, &f).await?.len(), 1);
        let f = Filter { capcode: Some(1420999), ..Default::default() };
        assert_eq!(meldingen(&db, &f).await?[0].tekst, tekst);
        let f = Filter { voor: Some(alle[0].tijd.clone()), ..Default::default() };
        assert_eq!(meldingen(&db, &f).await?.len(), 1);
        let f = Filter { na: Some(alle[0].tijd.clone()), ..Default::default() };
        assert_eq!(meldingen(&db, &f).await?.len(), 1);
        let f = Filter { na: Some("2026-10-30T08:59:00Z".into()), voor: Some("2026-10-30T09:01:00Z".into()), ..Default::default() };
        assert_eq!(meldingen(&db, &f).await?.len(), 1);

        node_status(&db, &json!({"node":"core","serial_connected":true,"messages_total":5,"zenoh_peers":2,
            "updated_at":"2026-10-30T10:00:00+01:00","decoder":{"vbat":3.9},"last_sync":{"rssi":-104.5}})).await?;
        let n = nodes(&db).await?;
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].vbat, Some(3.9));

        // live: nieuw, bijgewerkt, nieuw, node
        let mut acties = vec![];
        while let Ok(Ok(s)) = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv()).await {
            acties.push(match serde_json::from_str::<LiveEvent>(&s)? {
                LiveEvent::Melding { actie, .. } => format!("{actie:?}"),
                LiveEvent::Node { status } => format!("node {}", status.node),
                LiveEvent::Hallo { .. } | LiveEvent::Rijen { .. } | LiveEvent::Fout { .. } | LiveEvent::Helikopters { .. } => "anders".into(),
            });
        }
        assert_eq!(acties, ["Nieuw", "Bijgewerkt", "Nieuw", "node core"]);

        let s = stats(&db, &StatsCache::default(), 24 * 31).await;
        // tijd van de testberichten kan buiten het venster vallen; alleen de vorm controleren
        assert!(s.is_ok(), "{s:?}");

        // regio en testoproepen
        assert_eq!(alle[1].regio, Some(17));
        assert!(!alle[1].test);
        ingest(&db, &bericht("core", "2026-10-30T10:06:00+01:00", "TESTOPROEP MOB", vec![1180000], -100.0)).await?;
        ingest(&db, &bericht("core", "2026-10-30T10:07:00+01:00", "A1 Rit 12345 Leeuwarden", vec![220001], -100.0)).await?;
        assert_eq!(meldingen(&db, &Filter::default()).await?.len(), 4);
        assert_eq!(meldingen(&db, &Filter { test: Some(false), ..Default::default() }).await?.len(), 3);
        let r = meldingen(&db, &Filter { regio: Some("2,11".into()), ..Default::default() }).await?;
        assert_eq!(r.iter().map(|m| m.tekst.as_str()).collect::<Vec<_>>(), ["A1 Rit 12345 Leeuwarden"]);
        // oudere melding zonder kenmerken: aanvullen rekent ze uit
        db.query("CREATE melding CONTENT { tijd: d'2026-10-29T10:00:00Z', tekst: 'A2 Almkerk rit: 195460', capcodes: [], \
                  discipline: 'ambulance', prio: 'medium', soort: 'alpha', nodes: [] }").await?.check()?;
        assert_eq!(aanvullen(&db).await?, 1);
        assert_eq!(aanvullen(&db).await?, 0);
        let r = meldingen(&db, &Filter { regio: Some("20".into()), ..Default::default() }).await?;
        assert_eq!(r.len(), 1);
        // capcodes: eenheden erbij, regio en discipline uit capcode.nl als de tekst ze niet geeft
        ingest(&db, &bericht("core", "2026-10-30T10:08:00+01:00", "Graag contact OC aub", vec![302231], -100.0)).await?;
        let m = meldingen(&db, &Filter { zoek: Some("graag contact".into()), ..Default::default() }).await?.remove(0);
        assert_eq!((m.regio, m.discipline.as_str(), m.eenheden.len()), (Some(2), "ambulance", 1));
        assert_eq!(m.eenheden[0].regio, "Friesland");
        // samenvoegen met een extra capcode: eenheden groeien mee
        ingest(&db, &bericht("zolder", "2026-10-30T10:08:01+01:00", "Graag contact OC aub", vec![120999], -99.0)).await?;
        let m = meldingen(&db, &Filter { zoek: Some("graag contact".into()), ..Default::default() }).await?.remove(0);
        assert_eq!(m.eenheden.iter().map(|e| e.capcode).collect::<Vec<_>>(), [302231, 120999]);
        // eenheid met post (Buitenpost) en een zonder: beide op te slaan
        ingest(&db, &bericht("core", "2026-10-30T10:30:00+01:00", "P 1 BFR-01 BR woning Stationsstraat Buitenpost", vec![303102, 1], -100.0)).await?;
        let m = meldingen(&db, &Filter { zoek: Some("stationsstraat buitenpost".into()), ..Default::default() }).await?.remove(0);
        assert_eq!(m.eenheden[0].post.as_ref().map(|p| p.plaats.as_str()), Some("Buitenpost"));
        // Locatie via PDOK (echte opvraging) en de regio op die plek; tweede keer uit de cache
        ingest(&db, &bericht("core", "2026-10-30T10:09:00+01:00", "B2 AMBU 17211 Kleiweg 3045PM Rotterdam ROTTDM bon 168931", vec![], -100.0)).await?;
        while crate::geo::portie(&db, None).await? > 0 {}
        let m = meldingen(&db, &Filter { zoek: Some("kleiweg".into()), ..Default::default() }).await?.remove(0);
        let l = m.locatie.expect("locatie");
        assert!((l.lat - 51.945).abs() < 0.01 && (l.lon - 4.464).abs() < 0.01, "{l:?}");
        assert_eq!((l.gemeente.as_str(), m.regio), ("Rotterdam", Some(17)));
        let cache: Vec<Value> = db.query("SELECT * FROM geocache").await?.take(0)?;
        assert!(!cache.is_empty());
        // Soort incident en ziekenhuis, filter op soort
        ingest(&db, &bericht("core", "2026-10-30T10:10:00+01:00", "B2 AZLDP (88) SEH Simon Smitweg LEIDDP : 16175", vec![], -100.0)).await?;
        let r = meldingen(&db, &Filter { incident: Some("besteld".into()), ..Default::default() }).await?;
        assert_eq!(r[0].soort, "alpha", "FLEX-soort blijft staan");
        // ook de eerdere "B2 AMBU 17211 Kleiweg ..." is besteld vervoer
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].ziekenhuis.as_deref(), Some("Alrijne, Leiderdorp"));
        // Bundelen: tweede melding op hetzelfde adres binnen 45 min hoort bij hetzelfde incident
        ingest(&db, &bericht("core", "2026-10-30T10:15:00+01:00", "P 1 BRT-01 BR woning Kleiweg 3045PM Rotterdam", vec![], -100.0)).await?;
        ingest(&db, &bericht("core", "2026-10-30T10:20:00+01:00", "A1 AMBU 17211 Kleiweg 3045PM Rotterdam ROTTDM bon 1", vec![], -100.0)).await?;
        while crate::geo::portie(&db, None).await? > 0 {}
        let r = meldingen(&db, &Filter { zoek: Some("kleiweg".into()), ..Default::default() }).await?;
        let b: Vec<_> = r.iter().filter(|m| m.incident.as_deref() != Some("besteld")).collect();
        assert_eq!(b.len(), 2);
        assert!(b[0].bundel.is_some() && b[0].bundel == b[1].bundel && b[0].bundel_n == Some(2), "{:?}", b.iter().map(|m| (&m.bundel, m.bundel_n)).collect::<Vec<_>>());
        assert_eq!(bundel(&db, b[0].bundel.as_ref().unwrap()).await?.len(), 2);
        // Verse melding: weer van Open-Meteo erbij (echte opvraging), via de cache
        let nu = chrono::Utc::now().to_rfc3339();
        ingest(&db, &bericht("core", &nu, "P 2 BFR-02 Liftopsluiting Stationsstraat 8601 Sneek", vec![], -100.0)).await?;
        while crate::geo::portie(&db, None).await? > 0 {}
        let m = meldingen(&db, &Filter { zoek: Some("liftopsluiting stationsstraat".into()), ..Default::default() }).await?.remove(0);
        let w = m.weer.expect("weer");
        assert!((-30.0..45.0).contains(&w.temp) && w.wind_kmh >= 0.0, "{w:?}");
        let s = stats(&db, &StatsCache::default(), 24 * 365).await?;
        assert!(s.per_regio.iter().any(|t| t.sleutel == "2" && t.aantal >= 1), "{:?}", s.per_regio);
        assert_eq!(s.per_uur.iter().map(|t| t.aantal).sum::<u64>(), s.totaal);
        assert_eq!(s.per_discipline.iter().map(|t| t.aantal).sum::<u64>(), s.totaal);
        assert!(s.per_dag_uur.iter().sum::<u32>() >= 1 && s.per_incident.iter().any(|t| t.sleutel == "liftopsluiting"), "{s:?}");
        // Verminkte kopie eerst, daarna de schone en een afgekapte: één melding met de schone tekst
        let schoon = "P 1 123456 Letsel Kerkstraat Ergens";
        ingest(&db, &bericht("core", "2026-10-30T11:00:00+01:00", "P 1 123456 Let? Kerkstraat Ergens", vec![404040], -100.0)).await?;
        ingest(&db, &bericht("zolder", "2026-10-30T11:00:01+01:00", schoon, vec![404040], -99.0)).await?;
        ingest(&db, &bericht("core", "2026-10-30T11:00:02+01:00", "P 1 123456 Letsel Kerkst", vec![404040], -100.0)).await?;
        // Opvolgende rit op dezelfde capcode is een eigen melding
        ingest(&db, &bericht("core", "2026-10-30T11:00:03+01:00", "P 1 123457 Letsel Kerkstraat Ergens", vec![404040], -100.0)).await?;
        let r = meldingen(&db, &Filter { zoek: Some("kerkstraat".into()), ..Default::default() }).await?;
        let teksten: Vec<_> = r.iter().map(|m| m.tekst.as_str()).collect();
        assert_eq!(teksten, ["P 1 123457 Letsel Kerkstraat Ergens", schoon], "{teksten:?}");
        assert_eq!(r[1].nodes, vec!["core", "zolder"]);
        // Zelfde frame (2 s), T-Echo zwaar verminkt met een bitfout in het ritnummer: toch één melding, schone tekst
        ingest(&db, &bericht("core", "2026-10-30T11:30:00+01:00", "B1 Erg?n# rit: 220232", vec![505050], -100.0)).await?;
        ingest(&db, &bericht("sdr-bee", "2026-10-30T11:30:02+01:00", "B1 Ergens rit: 220233", vec![505050], -99.0)).await?;
        // 20 s later en schoon tegen verminkt: weer streng, dus een eigen melding
        ingest(&db, &bericht("core", "2026-10-30T11:30:22+01:00", "B1 Erg?n# rit: 220234", vec![505050], -100.0)).await?;
        let r = meldingen(&db, &Filter { capcode: Some(505050), ..Default::default() }).await?;
        let teksten: Vec<_> = r.iter().map(|m| m.tekst.as_str()).collect();
        assert_eq!(teksten, ["B1 Erg?n# rit: 220234", "B1 Ergens rit: 220233"], "{teksten:?}");
        // Overgang geo 3 -> 4: met plek direct naar 4, zonder plek blijft 3 (opnieuw zoeken)
        db.query("UPDATE melding SET geo_v = 3").await?.check()?;
        let met: Vec<Value> = db.query("SELECT id FROM melding WHERE locatie != NONE").await?.take(0)?;
        assert!(!met.is_empty());
        assert_eq!(crate::geo::overgang_v4(&db).await?, met.len());
        let drie: Vec<Value> = db.query("SELECT id FROM melding WHERE geo_v = 3 AND locatie != NONE").await?.take(0)?;
        assert!(drie.is_empty());
        assert_eq!(crate::geo::overgang_v4(&db).await?, 0);
        Ok(())
    }
}
