//! p2000-web — P2000-webapp voor de CoreMP135, in de stijl van 112radar.nl.
//!
//!   Zenoh `p2000/*/msg`, `p2000/*/status` (+ backfill uit `p2000/*/history`)
//!     -> SurrealDB-server (ws://)
//!     -> live queries -> WebSocket `/api/live` -> egui/WASM-frontend (`p2000-ui`)
//!
//! REST: `/api/meldingen`, `/api/nodes`, `/api/stats` (zie `p2000_model::api`). Eigen SurrealQL via
//! `/api/query` en `/api/tabel` (WebSocket met eigen live query) draait als een aparte gebruiker met rol
//! VIEWER, zodat bezoekers alleen kunnen lezen. Statische bestanden
//! (index.html, p2000-ui.js, p2000-ui_bg.wasm) uit `--static-dir`.

mod capcodes;
mod db;
mod deel;
mod extern_data;
mod fcm;
mod feed;
mod geo;
mod helis;
mod mcp;
mod push;
mod samenvoegen;
mod webhook;

use std::path::PathBuf;
use std::time::Duration;

use actix_web::{get, middleware, post, web, App, HttpRequest, HttpResponse, HttpServer, Responder};
use anyhow::{anyhow, Result};
use clap::Parser;
use futures_util::StreamExt;
use p2000_model::api::LiveEvent;
use p2000_model::vraag::Vraag;
use p2000_model::Message;
use serde::Deserialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, watch, Semaphore};
use tracing::{debug, info, warn};

#[derive(Parser, Debug, Clone)]
#[command(version, about)]
struct Args {
    /// HTTP-adres van de webapp.
    #[arg(long, env = "P2000WEB_LISTEN", default_value = "0.0.0.0:8080")]
    listen: String,

    /// SurrealDB-server, bijv. ws://192.0.2.20:8000.
    #[arg(long, env = "P2000WEB_DB", default_value = "ws://127.0.0.1:8000")]
    db: String,

    /// Database-gebruiker op namespace/database `p2000`.
    #[arg(long, env = "P2000WEB_DB_USER", default_value = "p2000")]
    db_user: String,

    /// Wachtwoord van de database-gebruiker.
    #[arg(long, env = "P2000WEB_DB_PASS", hide_env_values = true)]
    db_pass: Option<String>,

    /// Alleen-lezen gebruiker (rol VIEWER) voor eigen query's uit de frontend.
    #[arg(long, env = "P2000WEB_DB_LEZER", default_value = "p2000_lezer")]
    db_lezer: String,

    /// Wachtwoord van de alleen-lezen gebruiker; zonder wachtwoord zijn `/api/query` en `/api/tabel` uit.
    #[arg(long, env = "P2000WEB_DB_LEZER_PASS", hide_env_values = true)]
    db_lezer_pass: Option<String>,

    /// Map met de gebouwde frontend (index.html + wasm).
    #[arg(long, env = "P2000WEB_STATIC", default_value = "/usr/local/share/p2000-web")]
    static_dir: PathBuf,

    /// Meldingen ouder dan dit aantal dagen worden verwijderd.
    #[arg(long, env = "P2000WEB_BEWAAR_DAGEN", default_value_t = 90)]
    bewaar_dagen: u32,

    #[arg(long, env = "P2000_PREFIX", default_value = "p2000")]
    prefix: String,

    /// Zenoh-modus: `client` (via de lokale zenohd) of `peer`.
    #[arg(long, env = "P2000WEB_ZENOH_MODE", default_value = "client", value_parser = ["peer", "client"])]
    zenoh_mode: String,

    /// Zenoh-endpoints (komma-gescheiden), bijv. tcp/127.0.0.1:7447.
    #[arg(long, env = "P2000WEB_CONNECT", value_delimiter = ',', default_value = "tcp/127.0.0.1:7447")]
    connect: Vec<String>,

    /// Verrijkte meldingen op Zenoh `<prefix>/verrijkt` publiceren (Home Assistant "in de buurt").
    #[arg(long, env = "P2000WEB_VERRIJKT", default_value_t = true, action = clap::ArgAction::Set)]
    verrijkt: bool,

    /// Print een nieuw VAPID-sleutelpaar (PRIV/PUB, base64url) en stop; voor de push-configuratie.
    #[arg(long, default_value_t = false)]
    vapid_genereer: bool,

    /// Optioneel lokaal JSON-bestand met opstelpunten/masten voor de kaartlaag `/api/masten`
    /// (`[{naam, lat, lon, soort?, hoogte_m?, notitie?}]`). C2000/P2000 staat niet in het Antenneregister;
    /// zonder bestand geeft `/api/masten` een lege lijst terug.
    #[arg(long, env = "P2000WEB_MASTEN")]
    masten_pad: Option<PathBuf>,

    /// Optionele KNMI Open Data API-sleutel voor `/api/waarschuwingen` (polygonen code geel/oranje/rood).
    #[arg(long, env = "KNMI_API_KEY", hide_env_values = true)]
    knmi_api_key: Option<String>,
}

/// Eenvoudige tellers voor `/metrics` (Prometheus-tekstformaat).
#[derive(Default)]
struct Metrics {
    ingest_ok: AtomicU64,
    ingest_retries: AtomicU64,
    ws_lagged: AtomicU64,
    ws_actief: AtomicU64,
}

struct State {
    db: db::Db,
    lezer: Option<Lezer>,
    live: broadcast::Sender<Arc<str>>,
    helis: watch::Receiver<Vec<p2000_model::api::Heli>>,
    vapid: Option<push::Vapid>,
    fcm: Option<std::sync::Arc<fcm::Fcm>>,
    stats: Arc<db::StatsCache>,
    masten: Arc<Vec<serde_json::Value>>,
    extern_cache: Arc<extern_data::ExternCache>,
    knmi_api_key: Option<String>,
    ingest_tx: mpsc::Sender<Binnen>,
    metrics: Arc<Metrics>,
}

/// De alleen-lezen gebruiker, voor query's van bezoekers.
struct Lezer {
    /// Gedeelde verbinding voor `/api/query`.
    db: db::Db,
    url: String,
    login: (String, String),
    /// Elke open tabel heeft een eigen verbinding (zie `api_tabel`); dit begrenst het aantal.
    tabellen: Arc<Semaphore>,
}

const MAX_TABELLEN: usize = 32;

/// Een query van een bezoeker mag niet eindeloos lopen.
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);
/// Zoeken (zoek=) is een volledige scan over alle meldingen: een zeldzame term duurt zo'n 30-40 s (dec 2026, 170k).
const MELDINGEN_TIMEOUT: Duration = Duration::from_secs(60);
/// Beginstand van `/api/tabel`.
const TABEL_RIJEN: u32 = 500;

enum Binnen {
    Melding(Box<Message>),
    Status(serde_json::Value),
}

#[derive(Deserialize)]
struct StatsQuery {
    uren: Option<u32>,
}

#[derive(Deserialize)]
struct TabelQuery {
    #[serde(default)]
    waar: String,
}

fn fout(e: anyhow::Error) -> actix_web::Error {
    warn!("api: {e:#}");
    actix_web::error::ErrorInternalServerError(e.to_string())
}

/// Statisch bestand (`.wasm` of `.js`) vooraf met brotli gecomprimeerd door `scripts/build-web.sh`.
async fn statisch_br(req: HttpRequest, dir: PathBuf, naam: &str, mime: &str) -> actix_web::Result<HttpResponse> {
    use actix_web::http::header::{self, ContentEncoding, HeaderValue};
    let wil_br = req
        .headers()
        .get(header::ACCEPT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|e| e.split(';').next().map(str::trim) == Some("br")));
    let br = dir.join(format!("{naam}.br"));
    let f = if wil_br && br.exists() {
        actix_files::NamedFile::open_async(&br).await?.set_content_encoding(ContentEncoding::Brotli)
    } else {
        actix_files::NamedFile::open_async(dir.join(naam)).await?
    };
    let mut res = f.set_content_type(mime.parse().expect("mime")).into_response(&req);
    res.headers_mut().insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    let cache = if req.query_string().split('&').any(|p| p.starts_with("v=")) {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=300"
    };
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Ok(res)
}

async fn wasm(req: HttpRequest, dir: PathBuf) -> actix_web::Result<HttpResponse> {
    statisch_br(req, dir, "p2000-ui_bg.wasm", "application/wasm").await
}

async fn ui_js(req: HttpRequest, dir: PathBuf) -> actix_web::Result<HttpResponse> {
    statisch_br(req, dir, "p2000-ui.js", "application/javascript; charset=utf-8").await
}

#[get("/masten")]
async fn api_masten(st: web::Data<State>) -> impl Responder {
    web::Json(st.masten.as_ref().clone())
}

#[get("/kazernes")]
async fn api_kazernes() -> HttpResponse {
    HttpResponse::Ok()
        .content_type("application/json; charset=utf-8")
        .insert_header(("Cache-Control", "public, max-age=86400"))
        .body(include_str!("kazernes.json"))
}

#[get("/ziekenhuizen")]
async fn api_ziekenhuizen() -> HttpResponse {
    HttpResponse::Ok()
        .content_type("application/json; charset=utf-8")
        .insert_header(("Cache-Control", "public, max-age=86400"))
        .body(include_str!("ziekenhuizen.json"))
}

#[get("/politie")]
async fn api_politie() -> HttpResponse {
    HttpResponse::Ok()
        .content_type("application/json; charset=utf-8")
        .insert_header(("Cache-Control", "public, max-age=86400"))
        .body(include_str!("politie.json"))
}

#[get("/redding")]
async fn api_redding() -> HttpResponse {
    HttpResponse::Ok()
        .content_type("application/json; charset=utf-8")
        .insert_header(("Cache-Control", "public, max-age=86400"))
        .body(include_str!("redding.json"))
}

#[get("/verkeer")]
async fn api_verkeer(st: web::Data<State>) -> impl Responder {
    web::Json(extern_data::verkeer(&st.extern_cache).await)
}

#[get("/waarschuwingen")]
async fn api_waarschuwingen(st: web::Data<State>) -> impl Responder {
    web::Json(extern_data::waarschuwingen(&st.extern_cache, st.knmi_api_key.as_deref()).await)
}

fn laad_masten(pad: Option<&std::path::Path>) -> Vec<serde_json::Value> {
    let Some(p) = pad else { return Vec::new() };
    let Ok(raw) = std::fs::read_to_string(p) else {
        warn!("masten-bestand niet leesbaar: {}", p.display());
        return Vec::new();
    };
    match serde_json::from_str::<Vec<serde_json::Value>>(&raw) {
        Ok(v) => {
            info!("masten: {} opstelpunten geladen uit {}", v.len(), p.display());
            v
        }
        Err(e) => {
            warn!("masten-bestand {}: {e}", p.display());
            Vec::new()
        }
    }
}

#[get("/meldingen")]
async fn api_meldingen(st: web::Data<State>, q: web::Query<db::Filter>) -> actix_web::Result<impl Responder> {
    controleer_q(&q)?;
    Ok(web::Json(meldingen_begrensd(&st, &q).await?))
}

/// `db::meldingen` met dezelfde tijdslimiet als de builder (zoek=/q= komen van buiten).
async fn meldingen_begrensd(st: &State, f: &db::Filter) -> actix_web::Result<Vec<p2000_model::api::Melding>> {
    match tokio::time::timeout(MELDINGEN_TIMEOUT, db::meldingen(&st.db, f)).await {
        Ok(r) => r.map_err(fout),
        Err(_) => Err(actix_web::error::ErrorRequestTimeout("query duurde langer dan 60 s")),
    }
}

/// Een ongeldige `q=` (builder-filter) is een fout van de aanvrager (400), geen serverfout.
fn controleer_q(f: &db::Filter) -> actix_web::Result<()> {
    if let Some(q) = f.q.as_deref().filter(|q| !q.trim().is_empty()) {
        let v = Vraag::van_url(q).map_err(actix_web::error::ErrorBadRequest)?;
        v.waar(&mut |_| String::new()).map_err(actix_web::error::ErrorBadRequest)?;
    }
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
struct BuilderOpties {
    q: Option<String>,
    /// `csv` voor een CSV-bestand, anders JSON.
    formaat: Option<String>,
}

/// Query builder: `GET /api/builder?q=…[&formaat=csv]` (q = `Vraag::naar_url`, of gewone JSON).
#[get("/builder")]
async fn api_builder_get(st: web::Data<State>, o: web::Query<BuilderOpties>) -> actix_web::Result<HttpResponse> {
    let v = Vraag::van_url(o.q.as_deref().unwrap_or("{}")).map_err(actix_web::error::ErrorBadRequest)?;
    builder_antwoord(&st, &v, o.formaat.as_deref()).await
}

/// Query builder met de vraag als JSON-body.
#[post("/builder")]
async fn api_builder_post(st: web::Data<State>, v: web::Json<Vraag>, o: web::Query<BuilderOpties>) -> actix_web::Result<HttpResponse> {
    builder_antwoord(&st, &v, o.formaat.as_deref()).await
}

async fn builder_antwoord(st: &State, v: &Vraag, formaat: Option<&str>) -> actix_web::Result<HttpResponse> {
    v.sql(&mut |_| String::new()).map_err(actix_web::error::ErrorBadRequest)?;
    let db = lezer(st)?.db.clone();
    let rijen = match tokio::time::timeout(QUERY_TIMEOUT, db::builder(&db, v)).await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => return Err(actix_web::error::ErrorBadRequest(format!("{e:#}"))),
        Err(_) => return Err(actix_web::error::ErrorRequestTimeout("query duurde langer dan 10 s")),
    };
    Ok(if formaat == Some("csv") {
        HttpResponse::Ok()
            .content_type("text/csv; charset=utf-8")
            .insert_header(("Content-Disposition", "attachment; filename=\"p2000.csv\""))
            .body(csv(&rijen, &v.kolomnamen()))
    } else {
        HttpResponse::Ok().json(rijen)
    })
}

/// Rijen (objecten) als CSV; eerst de kolommen in `volgorde`, dan wat er verder in voorkomt.
fn csv(rijen: &[serde_json::Value], volgorde: &[String]) -> String {
    let mut kolommen: Vec<String> = volgorde.to_vec();
    for r in rijen {
        for k in r.as_object().into_iter().flat_map(|o| o.keys()) {
            if !kolommen.contains(k) {
                kolommen.push(k.clone());
            }
        }
    }
    let cel = |v: Option<&serde_json::Value>| -> String {
        let t = match v {
            None | Some(serde_json::Value::Null) => String::new(),
            Some(serde_json::Value::String(s)) => s.clone(),
            Some(v) => v.to_string(),
        };
        if t.contains([',', '"', '\n', '\r']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t }
    };
    let mut uit = kolommen.join(",") + "\r\n";
    for r in rijen {
        uit += &kolommen.iter().map(|k| cel(r.get(k))).collect::<Vec<_>>().join(",");
        uit += "\r\n";
    }
    uit
}

#[get("/bundel/{id}")]
async fn api_bundel(st: web::Data<State>, id: web::Path<String>) -> actix_web::Result<impl Responder> {
    Ok(web::Json(db::bundel(&st.db, &id).await.map_err(fout)?))
}

#[get("/melding/{id}")]
async fn api_melding(st: web::Data<State>, id: web::Path<String>) -> actix_web::Result<impl Responder> {
    Ok(web::Json(db::melding(&st.db, &id).await.map_err(fout)?))
}

#[get("/helikopters")]
async fn api_helikopters(st: web::Data<State>) -> impl Responder {
    web::Json(st.helis.borrow().clone())
}

/// Eenvoudige operationele cijfers (Prometheus-tekstformaat), zonder extra dependencies.
#[get("/metrics")]
async fn api_metrics(st: web::Data<State>) -> HttpResponse {
    let q_diepte = st.ingest_tx.max_capacity() - st.ingest_tx.capacity();
    let q_max = st.ingest_tx.max_capacity();
    let body = format!(
        "# TYPE p2000_ingest_ok_total counter\n\
         p2000_ingest_ok_total {}\n\
         # TYPE p2000_ingest_retries_total counter\n\
         p2000_ingest_retries_total {}\n\
         # TYPE p2000_ingest_queue_depth gauge\n\
         p2000_ingest_queue_depth {}\n\
         # TYPE p2000_ingest_queue_capacity gauge\n\
         p2000_ingest_queue_capacity {}\n\
         # TYPE p2000_ws_active gauge\n\
         p2000_ws_active {}\n\
         # TYPE p2000_ws_lagged_total counter\n\
         p2000_ws_lagged_total {}\n",
        st.metrics.ingest_ok.load(Ordering::Relaxed),
        st.metrics.ingest_retries.load(Ordering::Relaxed),
        q_diepte,
        q_max,
        st.metrics.ws_actief.load(Ordering::Relaxed),
        st.metrics.ws_lagged.load(Ordering::Relaxed),
    );
    HttpResponse::Ok().content_type("text/plain; version=0.0.4; charset=utf-8").body(body)
}

#[derive(Deserialize)]
struct LopendQuery {
    minuten: Option<u32>,
}

#[get("/lopend")]
async fn api_lopend(st: web::Data<State>, q: web::Query<LopendQuery>) -> actix_web::Result<impl Responder> {
    Ok(web::Json(db::lopend(&st.db, q.minuten.unwrap_or(30)).await.map_err(fout)?))
}

/// RSS 2.0-feed, met dezelfde filterparameters als `/api/meldingen` (regio, discipline, prio, zoek, …).
/// Standaard 50 items zonder testoproepen. Extra: `titel=volledig|tekst|kort` voor de itemtitel (zie `deel::RssTitel`).
#[get("/rss")]
async fn api_rss(req: HttpRequest, st: web::Data<State>, q: web::Query<db::Filter>, o: web::Query<RssOpties>) -> actix_web::Result<HttpResponse> {
    let mut f = q.into_inner();
    controleer_q(&f)?;
    f.limit = Some(f.limit.unwrap_or(50).min(200));
    f.test = Some(f.test.unwrap_or(false));
    let meldingen = meldingen_begrensd(&st, &f).await?;
    let label = feed_label(&f);
    Ok(HttpResponse::Ok()
        .content_type("application/rss+xml; charset=utf-8")
        .body(deel::rss(&meldingen, &externe_url(&req), &label, deel::RssTitel::van(o.titel.as_deref()))))
}

#[derive(Debug, Default, Deserialize)]
struct RssOpties {
    titel: Option<String>,
}

fn feed_label(f: &db::Filter) -> String {
    let mut p = Vec::new();
    if let Some(r) = &f.regio {
        let namen: Vec<&str> = r.split(',').filter_map(|n| n.trim().parse::<u8>().ok()).map(p2000_model::regio::naam).collect();
        if !namen.is_empty() {
            p.push(namen.join(", "));
        }
    }
    if let Some(d) = &f.discipline {
        p.push(d.clone());
    }
    if let Some(z) = f.zoek.as_deref().filter(|z| !z.trim().is_empty()) {
        p.push(format!("“{}”", z.trim()));
    }
    if f.q.as_deref().is_some_and(|q| !q.trim().is_empty()) {
        p.push("eigen query".into());
    }
    p.join(" · ")
}

#[get("/nodes")]
async fn api_nodes(st: web::Data<State>) -> actix_web::Result<impl Responder> {
    Ok(web::Json(db::nodes(&st.db).await.map_err(fout)?))
}

#[get("/stats")]
async fn api_stats(st: web::Data<State>, q: web::Query<StatsQuery>) -> actix_web::Result<impl Responder> {
    Ok(web::Json(db::stats(&st.db, &st.stats, q.uren.unwrap_or(24)).await.map_err(fout)?))
}

#[get("/push/sleutel")]
async fn api_push_sleutel(st: web::Data<State>) -> actix_web::Result<impl Responder> {
    match &st.vapid {
        Some(v) => Ok(web::Json(serde_json::json!({ "sleutel": v.publiek_b64 }))),
        None => Err(actix_web::error::ErrorServiceUnavailable("push staat uit (geen VAPID-sleutel)")),
    }
}

#[post("/push/aanmelden")]
async fn api_push_aanmelden(st: web::Data<State>, body: web::Json<push::Aanmelding>) -> actix_web::Result<impl Responder> {
    if st.vapid.is_none() {
        return Err(actix_web::error::ErrorServiceUnavailable("push staat uit"));
    }
    push::aanmelden(&st.db, body.into_inner()).await.map_err(fout)?;
    Ok(HttpResponse::NoContent().finish())
}

#[derive(Deserialize)]
struct Afmelding {
    endpoint: String,
}

#[post("/push/afmelden")]
async fn api_push_afmelden(st: web::Data<State>, body: web::Json<Afmelding>) -> actix_web::Result<impl Responder> {
    push::afmelden(&st.db, &body.endpoint).await.map_err(fout)?;
    Ok(HttpResponse::NoContent().finish())
}

#[post("/fcm/aanmelden")]
async fn api_fcm_aanmelden(st: web::Data<State>, body: web::Json<fcm::Aanmelding>) -> actix_web::Result<impl Responder> {
    // Tokens mogen altijd registreren; versturen gebeurt pas als er een service-account is (P2000WEB_FCM_SA).
    fcm::aanmelden(&st.db, body.into_inner()).await.map_err(fout)?;
    Ok(HttpResponse::NoContent().finish())
}

#[derive(Deserialize)]
struct FcmAf {
    token: String,
}

#[post("/fcm/afmelden")]
async fn api_fcm_afmelden(st: web::Data<State>, body: web::Json<FcmAf>) -> actix_web::Result<impl Responder> {
    fcm::afmelden(&st.db, &body.token).await.map_err(fout)?;
    Ok(HttpResponse::NoContent().finish())
}

// Diagnose: stuurt één testnotificatie naar een token en geeft FCM's HTTP-code + body terug.
#[derive(Deserialize)]
struct FcmTest {
    token: String,
    #[serde(default)]
    id: String,
}
// Feed-proxy voor de wallboard-ticker (externe RSS/Atom; geen CORS).
#[derive(Deserialize)]
struct FeedQ {
    url: String,
}
#[get("/feed")]
async fn api_feed(q: web::Query<FeedQ>) -> actix_web::Result<impl Responder> {
    Ok(web::Json(feed::haal(&q.url).await))
}

// Afbeelding-proxy (thumbnails uit feeds; vermijdt CORS in de browser).
#[get("/img")]
async fn api_img(q: web::Query<FeedQ>) -> actix_web::Result<impl Responder> {
    match feed::afbeelding(&q.url).await {
        Some((bytes, mt)) => Ok(HttpResponse::Ok().content_type(mt).insert_header(("Cache-Control", "public, max-age=600")).body(bytes)),
        None => Ok(HttpResponse::NotFound().finish()),
    }
}

#[get("/fcm/test")]
async fn api_fcm_test(st: web::Data<State>, q: web::Query<FcmTest>) -> actix_web::Result<impl Responder> {
    let Some(fcm) = &st.fcm else {
        return Ok(HttpResponse::ServiceUnavailable().body("fcm uit"));
    };
    let (code, body) = fcm.stuur_een(&q.token, &q.id).await.map_err(fout)?;
    Ok(HttpResponse::Ok().json(serde_json::json!({ "code": code, "body": body })))
}

fn lezer(st: &State) -> actix_web::Result<&Lezer> {
    st.lezer.as_ref().ok_or_else(|| actix_web::error::ErrorServiceUnavailable("query's staan uit (geen alleen-lezen gebruiker)"))
}

/// Vrije SurrealQL als alleen-lezen gebruiker; één uitkomst per statement.
#[post("/query")]
async fn api_query(st: web::Data<State>, body: String) -> actix_web::Result<impl Responder> {
    let db = lezer(&st)?.db.clone();
    match tokio::time::timeout(QUERY_TIMEOUT, db::vrije_query(&db, body)).await {
        Ok(Ok(v)) => Ok(web::Json(v)),
        Ok(Err(e)) => Err(actix_web::error::ErrorBadRequest(format!("{e:#}"))),
        Err(_) => Err(actix_web::error::ErrorRequestTimeout("query duurde langer dan 10 s")),
    }
}

/// WebSocket voor de tabel: eerst `Rijen` (beginstand), daarna de events van een eigen `LIVE SELECT ... WHERE
/// <waar>` als alleen-lezen gebruiker. Bij een fout één `Fout` en dan dicht.
///
/// Elke tabel krijgt een eigen SurrealDB-verbinding: de SDK (3.3) stopt een live query bij het droppen van de
/// stroom met een anonieme sessie, wat de server weigert. Sluiten van de verbinding ruimt ze wel op.
#[get("/tabel")]
async fn api_tabel(
    req: HttpRequest,
    body: web::Payload,
    st: web::Data<State>,
    q: web::Query<TabelQuery>,
) -> actix_web::Result<HttpResponse> {
    let l = lezer(&st)?;
    let permit = l.tabellen.clone().try_acquire_owned().map_err(|_| actix_web::error::ErrorServiceUnavailable("te veel open tabellen"))?;
    let (url, login) = (l.url.clone(), l.login.clone());
    let (resp, mut session, mut inkomend) = actix_ws::handle(&req, body)?;
    let waar = q.into_inner().waar;
    actix_web::rt::spawn(async move {
        let _permit = permit;
        let stuur = |ev: &LiveEvent| serde_json::to_string(ev).unwrap_or_default();
        // Live query eerst, zodat er tussen beginstand en live niets gemist wordt
        let begin = tokio::time::timeout(QUERY_TIMEOUT, async {
            let db = db::verbind(&url, "p2000", Some(login)).await?;
            let live = db::tabel_live(&db, &waar).await?;
            let rijen = db::tabel_rijen(&db, &waar, TABEL_RIJEN).await?;
            anyhow::Ok(((db, live), rijen))
        })
        .await
        .unwrap_or_else(|_| Err(anyhow!("query duurde langer dan 10 s")));
        let (_db, mut live) = match begin {
            Ok((live, meldingen)) => {
                if session.text(stuur(&LiveEvent::Rijen { meldingen })).await.is_err() {
                    return;
                }
                live
            }
            Err(e) => {
                let _ = session.text(stuur(&LiveEvent::Fout { melding: format!("{e:#}") })).await;
                let _ = session.close(None).await;
                return;
            }
        };
        debug!("tabel live: {waar}");
        let mut ping = tokio::time::interval(Duration::from_secs(20));
        loop {
            tokio::select! {
                n = live.next() => match n {
                    Some(Ok(n)) => if let Some(ev) = db::naar_event(n) {
                        if session.text(stuur(&ev)).await.is_err() { break }
                    },
                    Some(Err(e)) => {
                        let _ = session.text(stuur(&LiveEvent::Fout { melding: e.to_string() })).await;
                        break;
                    }
                    None => break,
                },
                m = inkomend.next() => match m {
                    Some(Ok(actix_ws::Message::Ping(b))) => if session.pong(&b).await.is_err() { break },
                    Some(Ok(actix_ws::Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                _ = ping.tick() => if session.ping(b"").await.is_err() { break },
            }
        }
        let _ = session.close(None).await;
        // Hier gaan `live` en `_db` weg: de verbinding sluit en de server stopt de live query
    });
    Ok(resp)
}

/// Server-Sent Events: dezelfde live-stroom als `/api/live`, maar als eenvoudige HTTP-stream
/// (bruikbaar met `EventSource` in de browser of `curl -N`). Elk event is een `data:`-regel met JSON.
#[get("/sse")]
async fn api_sse(st: web::Data<State>) -> HttpResponse {
    use actix_web::web::Bytes;
    let rx = st.live.subscribe();
    let metrics = st.metrics.clone();
    let ping = tokio::time::interval(Duration::from_secs(25));
    let hallo = serde_json::to_string(&LiveEvent::Hallo { versie: env!("CARGO_PKG_VERSION").into() }).unwrap_or_default();
    let eerste = futures_util::stream::once(async move { Ok::<_, actix_web::Error>(Bytes::from(format!("retry: 3000\ndata: {hallo}\n\n"))) });
    let rest = futures_util::stream::unfold((rx, ping, metrics), |(mut rx, mut ping, metrics)| async move {
        tokio::select! {
            _ = ping.tick() => Some((Ok::<_, actix_web::Error>(Bytes::from_static(b": ping\n\n")), (rx, ping, metrics))),
            m = rx.recv() => match m {
                Ok(msg) => Some((Ok(Bytes::from(format!("data: {msg}\n\n"))), (rx, ping, metrics))),
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    metrics.ws_lagged.fetch_add(n, Ordering::Relaxed);
                    Some((Ok(Bytes::from_static(b"event: lagged\ndata: {}\n\n")), (rx, ping, metrics)))
                }
                Err(broadcast::error::RecvError::Closed) => None,
            },
        }
    });
    HttpResponse::Ok()
        .content_type("text/event-stream")
        .insert_header(("Cache-Control", "no-cache"))
        .insert_header(("X-Accel-Buffering", "no"))
        .streaming(eerste.chain(rest))
}

/// WebSocket: stuurt elke `LiveEvent` (uit de SurrealDB live queries) door als JSON-tekstframe.
#[get("/live")]
async fn api_live(req: HttpRequest, body: web::Payload, st: web::Data<State>) -> actix_web::Result<HttpResponse> {
    let (resp, mut session, mut inkomend) = actix_ws::handle(&req, body)?;
    let mut rx = st.live.subscribe();
    let metrics = st.metrics.clone();
    actix_web::rt::spawn(async move {
        metrics.ws_actief.fetch_add(1, Ordering::Relaxed);
        let hallo = LiveEvent::Hallo { versie: env!("CARGO_PKG_VERSION").into() };
        if session.text(serde_json::to_string(&hallo).unwrap_or_default()).await.is_err() {
            metrics.ws_actief.fetch_sub(1, Ordering::Relaxed);
            return;
        }
        let mut ping = tokio::time::interval(Duration::from_secs(20));
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    Ok(t) => if session.text(t.to_string()).await.is_err() { break },
                    // Client te traag: sluiten zodat die binnen ~3 s opnieuw verbindt en `herlaad()` uitvoert.
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        metrics.ws_lagged.fetch_add(n, Ordering::Relaxed);
                        debug!("ws: {n} events overgeslagen, sluiten voor herlaad");
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                m = inkomend.next() => match m {
                    Some(Ok(actix_ws::Message::Ping(b))) => if session.pong(&b).await.is_err() { break },
                    Some(Ok(actix_ws::Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                _ = ping.tick() => if session.ping(b"").await.is_err() { break },
            }
        }
        let _ = session.close(None).await;
        metrics.ws_actief.fetch_sub(1, Ordering::Relaxed);
    });
    Ok(resp)
}

// ---- Deelbare pagina's (OpenGraph), buiten /api zodat crawlers ze als gewone HTML-pagina zien ----

fn externe_url(req: &HttpRequest) -> String {
    let ci = req.connection_info();
    format!("{}://{}", ci.scheme(), ci.host())
}

fn html(body: String) -> HttpResponse {
    HttpResponse::Ok().content_type("text/html; charset=utf-8").body(body)
}

#[get("/melding/{id}")]
async fn deel_melding(req: HttpRequest, st: web::Data<State>, id: web::Path<String>) -> actix_web::Result<HttpResponse> {
    let base = externe_url(&req);
    Ok(match db::melding(&st.db, &id).await.map_err(fout)? {
        Some(m) => html(deel::pagina_melding(&m, &base)),
        None => HttpResponse::NotFound().content_type("text/html; charset=utf-8").body(deel::niet_gevonden(&base)),
    })
}

#[get("/incident/{id}")]
async fn deel_incident(req: HttpRequest, st: web::Data<State>, id: web::Path<String>) -> actix_web::Result<HttpResponse> {
    let base = externe_url(&req);
    let meldingen = db::bundel(&st.db, &id).await.map_err(fout)?;
    Ok(if meldingen.is_empty() {
        HttpResponse::NotFound().content_type("text/html; charset=utf-8").body(deel::niet_gevonden(&base))
    } else {
        html(deel::pagina_incident(&id, &meldingen, &base))
    })
}

#[get("/melding/{id}/kaart.png")]
async fn deel_melding_kaart(st: web::Data<State>, id: web::Path<String>) -> actix_web::Result<HttpResponse> {
    let m = db::melding(&st.db, &id).await.map_err(fout)?.ok_or_else(|| actix_web::error::ErrorNotFound("weg"))?;
    kaart_antwoord(deel::locatie(&m)).await
}

#[get("/incident/{id}/kaart.png")]
async fn deel_incident_kaart(st: web::Data<State>, id: web::Path<String>) -> actix_web::Result<HttpResponse> {
    let meldingen = db::bundel(&st.db, &id).await.map_err(fout)?;
    let plek = meldingen.iter().max_by(|a, b| a.tijd.cmp(&b.tijd)).and_then(deel::locatie);
    kaart_antwoord(plek).await
}

async fn kaart_antwoord(plek: Option<p2000_model::api::Locatie>) -> actix_web::Result<HttpResponse> {
    let l = plek.ok_or_else(|| actix_web::error::ErrorNotFound("geen plek"))?;
    let png = deel::kaart_png_gecachet(&l).await.map_err(fout)?;
    Ok(HttpResponse::Ok().content_type("image/png").insert_header(("Cache-Control", "public, max-age=86400")).body(png))
}

async fn zenoh_open(args: &Args) -> Result<zenoh::Session> {
    let mut cfg = zenoh::Config::default();
    cfg.insert_json5("mode", &format!("{:?}", args.zenoh_mode)).map_err(|e| anyhow!("{e}"))?;
    if args.zenoh_mode == "client" {
        cfg.insert_json5("listen/endpoints", "[]").map_err(|e| anyhow!("{e}"))?;
    }
    if !args.connect.is_empty() {
        cfg.insert_json5("connect/endpoints", &serde_json::to_string(&args.connect)?)
            .map_err(|e| anyhow!("{e}"))?;
    }
    zenoh::open(cfg).await.map_err(|e| anyhow!("zenoh open: {e}"))
}

/// Abonnementen op berichten en status, plus eenmalig de history van alle nodes.
async fn zenoh_ingest(
    session: zenoh::Session,
    prefix: String,
    tx: mpsc::Sender<Binnen>,
    mut stop: watch::Receiver<bool>,
) -> Result<()> {
    let msg = session.declare_subscriber(format!("{prefix}/*/msg")).await.map_err(|e| anyhow!("{e}"))?;
    let status = session.declare_subscriber(format!("{prefix}/*/status")).await.map_err(|e| anyhow!("{e}"))?;

    // Backfill: wat de nodes nog in het geheugen hebben (laatste 100 per node)
    match session.get(format!("{prefix}/*/history")).timeout(Duration::from_secs(5)).await {
        Ok(replies) => {
            let mut n = 0;
            while let Ok(r) = replies.recv_async().await {
                let Ok(sample) = r.result() else { continue };
                match serde_json::from_slice::<Vec<Message>>(&sample.payload().to_bytes()) {
                    Ok(v) => {
                        // Oudste eerst, zodat samenvoegen dezelfde volgorde heeft als live
                        for m in v.into_iter().rev() {
                            n += 1;
                            let _ = tx.send(Binnen::Melding(Box::new(m))).await;
                        }
                    }
                    Err(e) => warn!("history van {}: {e}", sample.key_expr()),
                }
            }
            info!("backfill: {n} berichten uit history");
        }
        Err(e) => warn!("history opvragen: {e}"),
    }

    loop {
        tokio::select! {
            _ = stop.changed() => {
                if *stop.borrow() {
                    return Ok(());
                }
            }
            s = msg.recv_async() => {
                let s = s.map_err(|e| anyhow!("{e}"))?;
                match serde_json::from_slice::<Message>(&s.payload().to_bytes()) {
                    Ok(m) => { let _ = tx.send(Binnen::Melding(Box::new(m))).await; }
                    Err(e) => debug!("onleesbaar bericht op {}: {e}", s.key_expr()),
                }
            }
            s = status.recv_async() => {
                let s = s.map_err(|e| anyhow!("{e}"))?;
                if let Ok(v) = serde_json::from_slice(&s.payload().to_bytes()) {
                    let _ = tx.send(Binnen::Status(v)).await;
                }
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,zenoh=warn,zenoh_transport=warn,surrealdb=warn,surrealdb::method::live=error".into()),
        )
        .init();
    let args = Args::parse();
    if args.vapid_genereer {
        let (priv_b64, pub_b64) = push::Vapid::genereer();
        println!("P2000WEB_VAPID_PRIV={priv_b64}");
        println!("PUB={pub_b64}");
        return Ok(());
    }
    let prefix = args.prefix.trim_end_matches('/').to_string();
    let vapid = push::Vapid::uit_env();
    if vapid.is_some() {
        info!("push aan (VAPID-sleutel geladen)");
    } else {
        info!("push uit (geen P2000WEB_VAPID_PRIV)");
    }
    let fcm = fcm::Fcm::uit_env().map(std::sync::Arc::new);
    info!("fcm {}", if fcm.is_some() { "aan (service-account geladen)" } else { "uit (geen P2000WEB_FCM_SA)" });
    let webhooks = std::sync::Arc::new(webhook::uit_env());

    let login = args.db_pass.clone().map(|p| (args.db_user.clone(), p));
    let db = db::open(&args.db, "p2000", login).await?;

    let lezer = match &args.db_lezer_pass {
        Some(p) => match db::verbind(&args.db, "p2000", Some((args.db_lezer.clone(), p.clone()))).await {
            Ok(db) => Some(Lezer {
                db,
                url: args.db.clone(),
                login: (args.db_lezer.clone(), p.clone()),
                tabellen: Arc::new(Semaphore::new(MAX_TABELLEN)),
            }),
            Err(e) => {
                warn!("alleen-lezen gebruiker {}: {e:#}; /api/query en /api/tabel staan uit", args.db_lezer);
                None
            }
        },
        None => {
            warn!("geen P2000WEB_DB_LEZER_PASS: /api/query en /api/tabel staan uit");
            None
        }
    };

    // Regio/test voor oudere meldingen, vóór de live query start (anders een stortvloed aan `bijgewerkt`)
    match db::aanvullen(&db).await {
        Ok(0) => {}
        Ok(n) => info!("regio/test aangevuld voor {n} meldingen"),
        Err(e) => warn!("aanvullen: {e:#}"),
    }
    match geo::overgang_v4(&db).await {
        Ok(0) => {}
        Ok(n) => info!("geo: {n} meldingen met een plek naar versie 4 gezet"),
        Err(e) => warn!("geo: overgang naar versie 4: {e:#}"),
    }

    let metrics = Arc::new(Metrics::default());
    let (stop_tx, stop_rx) = watch::channel(false);

    let (live_tx, _) = broadcast::channel::<Arc<str>>(256);
    tokio::spawn(db::live(db.clone(), live_tx.clone()));
    // Locaties via PDOK (nieuwste eerst, daarna de oude); verse meldingen met plek gaan naar `<prefix>/verrijkt`
    let (verrijkt_tx, mut verrijkt_rx) = mpsc::channel::<String>(64);
    tokio::spawn(geo::lokaliseren(db.clone(), verrijkt_tx));

    // Eén schrijver, zodat samenvoegen van gelijke berichten niet racet.
    // Bij een korte DB-storing wordt met oplopende wachttijd opnieuw geprobeerd; het kanaal geeft tegendruk.
    let (tx, mut rx) = mpsc::channel::<Binnen>(1024);
    let schrijver = {
        let db = db.clone();
        let metrics = metrics.clone();
        let mut stop = stop_rx.clone();
        tokio::spawn(async move {
            while let Some(b) = rx.recv().await {
                let mut wacht = Duration::from_millis(500);
                let mut poging = 0u32;
                loop {
                    let r = match &b {
                        Binnen::Melding(m) => db::ingest(&db, m).await,
                        Binnen::Status(v) => db::node_status(&db, v).await,
                    };
                    match r {
                        Ok(()) => {
                            metrics.ingest_ok.fetch_add(1, Ordering::Relaxed);
                            break;
                        }
                        Err(e) => {
                            poging += 1;
                            metrics.ingest_retries.fetch_add(1, Ordering::Relaxed);
                            if poging >= 6 || *stop.borrow() {
                                warn!("opslaan opgegeven na {poging} pogingen: {e:#}");
                                break;
                            }
                            warn!("opslaan mislukt (poging {poging}), opnieuw over {wacht:?}: {e:#}");
                            tokio::select! {
                                _ = tokio::time::sleep(wacht) => {}
                                _ = stop.changed() => {}
                            }
                            wacht = (wacht * 2).min(Duration::from_secs(10));
                        }
                    }
                }
            }
        })
    };

    let session = zenoh_open(&args).await?;
    {
        // Verrijkte meldingen: optioneel naar Zenoh (HA "in de buurt") en naar de push-abonnees
        let (s, sleutel) = (session.clone(), format!("{prefix}/verrijkt"));
        let (naar_zenoh, nb_db, push_vapid, nb_fcm, nb_webhooks) = (args.verrijkt, db.clone(), vapid.clone(), fcm.clone(), webhooks.clone());
        tokio::spawn(async move {
            while let Some(b) = verrijkt_rx.recv().await {
                if naar_zenoh {
                    if let Err(e) = s.put(&sleutel, b.clone()).await {
                        warn!("verrijkt publiceren: {e}");
                    }
                }
                let m = match serde_json::from_str::<serde_json::Value>(&b) {
                    Ok(m) => m,
                    Err(e) => {
                        warn!("verrijkt json: {e}");
                        continue;
                    }
                };
                if let Some(v) = &push_vapid {
                    match push::verstuur(&nb_db, v, &m).await {
                        Ok(n) if n > 0 => info!("push: {n} notificatie(s) verstuurd"),
                        Ok(_) => {}
                        Err(e) => warn!("push versturen: {e:#}"),
                    }
                }
                if let Some(f) = &nb_fcm {
                    match fcm::verstuur(&nb_db, f, &m).await {
                        Ok(n) if n > 0 => info!("fcm: {n} notificatie(s) verstuurd"),
                        Ok(_) => {}
                        Err(e) => warn!("fcm versturen: {e:#}"),
                    }
                }
                let wn = webhook::verstuur(&nb_webhooks, &m);
                if wn > 0 {
                    info!("webhook: {wn} verstuurd");
                }
            }
        });
    }
    info!("zenoh sessie {}", session.zid());
    let ingest_taak = {
        let (args, p, tx, mut stop) = (args.clone(), prefix.clone(), tx.clone(), stop_rx.clone());
        let mut s = session.clone();
        tokio::spawn(async move {
            // Bij een fout (bijv. herstart van zenohd) opnieuw abonneren, zo nodig met een nieuwe sessie;
            // de backfill daarna is onschuldig, dubbele meldingen worden samengevoegd
            loop {
                if *stop.borrow() {
                    break;
                }
                if let Err(e) = zenoh_ingest(s.clone(), p.clone(), tx.clone(), stop.clone()).await {
                    warn!("zenoh: {e:#}");
                }
                if *stop.borrow() {
                    break;
                }
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    _ = stop.changed() => break,
                }
                if s.is_closed() {
                    match zenoh_open(&args).await {
                        Ok(n) => s = n,
                        Err(e) => warn!("zenoh opnieuw openen: {e:#}"),
                    }
                }
                info!("zenoh: opnieuw abonneren");
            }
        })
    };

    {
        let (db, dagen) = (db.clone(), args.bewaar_dagen);
        tokio::spawn(async move {
            let mut t = tokio::time::interval(Duration::from_secs(3600));
            loop {
                t.tick().await;
                if let Err(e) = db::opruimen(&db, dagen).await {
                    warn!("opruimen: {e:#}");
                }
            }
        });
    }

    let (helis_tx, helis_rx) = watch::channel(Vec::new());
    tokio::spawn(helis::volgen(helis_tx, live_tx.clone()));
    // Statistiek niet bij het opstarten in één klap over 31 dagen trekken: vul alleen de laatste 24 uur vooraf,
    // de rest laadt `db::stats` in porties van 24 uur zodra iemand 7/30 dagen opvraagt (zonder de WS te blokkeren).
    let stats = Arc::new(db::StatsCache::default());
    {
        let (db, stats) = (db.clone(), stats.clone());
        tokio::spawn(async move {
            let t = std::time::Instant::now();
            match db::stats(&db, &stats, 24).await {
                Ok(s) => info!("statistiek: {} meldingen (24 uur) in de cache ({:.1} s)", s.totaal, t.elapsed().as_secs_f32()),
                Err(e) => warn!("statistiek vooraf: {e:#}"),
            }
        });
    }
    let masten = Arc::new(laad_masten(args.masten_pad.as_deref()));
    let extern_cache = Arc::new(extern_data::ExternCache::default());
    let state = web::Data::new(State {
        db,
        lezer,
        live: live_tx,
        helis: helis_rx,
        vapid,
        fcm,
        stats,
        masten,
        extern_cache,
        knmi_api_key: args.knmi_api_key.clone(),
        ingest_tx: tx.clone(),
        metrics,
    });
    // Eigen referentie op `tx` loslaten zodat `schrijver` netjes stopt zodra `ingest_taak` klaar is.
    drop(tx);
    let static_dir = args.static_dir.clone();
    if !static_dir.join("index.html").exists() {
        warn!("geen frontend in {} (index.html ontbreekt)", static_dir.display());
    }
    info!("http op {}", args.listen);
    let server = HttpServer::new(move || {
        App::new()
            .app_data(state.clone())
            .wrap(middleware::Compress::default())
            // Publieke, alleen-lezen data: ook bruikbaar vanuit webpagina's op andere domeinen
            .service(web::scope("/api").wrap(middleware::DefaultHeaders::new().add(("Access-Control-Allow-Origin", "*"))).service(api_meldingen).service(api_bundel).service(api_melding).service(api_lopend).service(api_rss).service(api_helikopters).service(api_nodes).service(api_masten).service(api_kazernes).service(api_ziekenhuizen).service(api_politie).service(api_redding).service(api_verkeer).service(api_waarschuwingen).service(api_stats).service(api_live).service(api_sse).service(api_metrics).service(api_query).service(api_tabel).service(api_push_sleutel).service(api_push_aanmelden).service(api_push_afmelden).service(api_fcm_aanmelden).service(api_fcm_afmelden).service(api_fcm_test).service(api_feed).service(api_img).service(api_builder_get).service(api_builder_post))
            // Deelbare pagina's met OpenGraph-preview (vóór de statische bestanden)
            .service(deel_melding_kaart)
            .service(deel_incident_kaart)
            .service(deel_melding)
            .service(deel_incident)
            .service(mcp::mcp_info)
            .service(mcp::mcp_post)
            .route("/p2000-ui_bg.wasm", web::get().to({
                let d = static_dir.clone();
                move |req: HttpRequest| wasm(req, d.clone())
            }))
            .route("/p2000-ui.js", web::get().to({
                let d = static_dir.clone();
                move |req: HttpRequest| ui_js(req, d.clone())
            }))
            .service(actix_files::Files::new("/", &static_dir).index_file("index.html"))
    })
    // De CoreMP135 heeft één core; twee workers is ruim voldoende
    .workers(2)
    .bind(&args.listen)?
    .run();
    let handle = server.handle();
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        r = server => r?,
        _ = tokio::signal::ctrl_c() => {
            info!("SIGINT ontvangen, netjes afsluiten");
            handle.stop(true).await;
        }
        _ = sigterm.recv() => {
            info!("SIGTERM ontvangen, netjes afsluiten");
            handle.stop(true).await;
        }
    }
    let _ = stop_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(5), ingest_taak).await;
    let _ = tokio::time::timeout(Duration::from_secs(10), schrijver).await;
    let _ = session.close().await;
    Ok(())
}

#[cfg(test)]
mod wasm_tests {
    use actix_web::{test, web, App, HttpRequest};

    #[actix_web::test]
    async fn wasm_met_en_zonder_brotli() {
        let d = std::env::temp_dir().join(format!("p2000-wasm-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("p2000-ui_bg.wasm"), b"plat").unwrap();
        std::fs::write(d.join("p2000-ui_bg.wasm.br"), b"br").unwrap();
        let app = test::init_service(App::new().route("/p2000-ui_bg.wasm", web::get().to({
            let d = d.clone();
            move |req: HttpRequest| super::wasm(req, d.clone())
        })))
        .await;
        for (ae, lijf, enc) in [("gzip, deflate, br, zstd", "br", Some("br")), ("gzip", "plat", None), ("brotli", "plat", None)] {
            let req = test::TestRequest::get().uri("/p2000-ui_bg.wasm").insert_header(("accept-encoding", ae)).to_request();
            let res = test::call_service(&app, req).await;
            assert_eq!(res.headers().get("content-encoding").map(|v| v.to_str().unwrap().to_string()).as_deref(), enc, "{ae}");
            assert_eq!(res.headers().get("content-type").unwrap(), "application/wasm");
            assert_eq!(test::read_body(res).await, lijf.as_bytes(), "{ae}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
