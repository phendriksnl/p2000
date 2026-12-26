//! Deelbare pagina's per melding en per incident: server-gerenderde HTML met OpenGraph-tags, zodat een
//! gedeelde link (WhatsApp, Mastodon, Signal, …) een nette preview toont — iets wat de WASM-app zelf niet
//! kan, omdat crawlers geen JavaScript draaien. De pagina zelf toont de melding en een knop naar de kaart.
//!
//! Het voorbeeldplaatje (`/melding/<id>/kaart.png`) wordt op de server samengesteld uit PDOK-BRT-tegels
//! (via `curl`, net als de geocoder), met een stip op de plek. Tegels worden in het geheugen bewaard.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::{Mutex, OnceLock};

use anyhow::{anyhow, Result};
use image::{ImageEncoder, ImageReader, RgbaImage};
use p2000_model::api::{Locatie, Melding};

const KAART_B: u32 = 768;
const KAART_H: u32 = 512;
const ZOOM: u32 = 14;

/// HTML-escape voor tekst in attributen en body.
fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

fn knip(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n - 1).collect();
        format!("{}…", t.trim_end())
    }
}

/// Korte plaatsaanduiding van een melding voor de titel.
fn plaats_van(m: &Melding) -> Option<String> {
    m.plaats
        .clone()
        .or_else(|| m.locatie.as_ref().map(|l| if !l.woonplaats.is_empty() { l.woonplaats.clone() } else { l.gemeente.clone() }).filter(|s| !s.is_empty()))
}

fn titel(m: &Melding) -> String {
    let mut t = String::new();
    if !m.discipline.is_empty() && m.discipline != "onbekend" {
        let mut c = m.discipline.chars();
        if let Some(e) = c.next() {
            t.push_str(&e.to_uppercase().collect::<String>());
            t.push_str(c.as_str());
        }
    }
    if let Some(p) = prio_label(m.prio) {
        if !t.is_empty() {
            t.push(' ');
        }
        t.push_str(p);
    }
    if let Some(p) = plaats_van(m) {
        if !t.is_empty() {
            t.push(' ');
        }
        t.push_str(&p);
    }
    if t.is_empty() {
        t = "Melding".into();
    }
    format!("P2000 · {t}")
}

fn prio_label(p: p2000_model::Prio) -> Option<&'static str> {
    match p {
        p2000_model::Prio::High => Some("prio 1"),
        p2000_model::Prio::Medium => Some("prio 2"),
        p2000_model::Prio::Low => Some("prio 3"),
        p2000_model::Prio::Unknown => None,
    }
}

fn beschrijving(m: &Melding) -> String {
    let mut d = String::new();
    if let Some(i) = &m.incident {
        d.push_str(p2000_model::incident::soort_naam(i));
        d.push_str(" — ");
    }
    d.push_str(&m.tekst);
    knip(&d, 200)
}

/// Gezamenlijke `<head>` met OpenGraph/Twitter-tags.
fn kop(titel: &str, beschrijving: &str, canon: &str, afbeelding: Option<&str>) -> String {
    let mut h = format!(
        r##"<!doctype html><html lang="nl"><head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{t}</title>
<meta name="description" content="{d}">
<meta property="og:type" content="website">
<meta property="og:site_name" content="P2000 Sneek">
<meta property="og:title" content="{t}">
<meta property="og:description" content="{d}">
<meta property="og:url" content="{u}">
<meta name="theme-color" content="#1b1b1b">
"##,
        t = esc(titel),
        d = esc(beschrijving),
        u = esc(canon),
    );
    if let Some(img) = afbeelding {
        h.push_str(&format!(
            r#"<meta property="og:image" content="{img}">
<meta property="og:image:width" content="{KAART_B}">
<meta property="og:image:height" content="{KAART_H}">
<meta name="twitter:card" content="summary_large_image">
"#,
            img = esc(img),
        ));
    } else {
        h.push_str("<meta name=\"twitter:card\" content=\"summary\">\n");
    }
    h.push_str(
        r#"<style>
:root{color-scheme:dark}
body{margin:0;background:#1b1b1b;color:#e6e6e6;font-family:system-ui,sans-serif;line-height:1.5}
.wrap{max-width:680px;margin:0 auto;padding:16px}
a{color:#7fb0ff}
.kaart{width:100%;height:auto;aspect-ratio:3/2;object-fit:cover;border-radius:10px;display:block;margin:12px 0;border:1px solid #333}
.tekst{background:#242424;border-radius:10px;padding:12px 14px;font-size:17px}
.meta{color:#aaa;font-size:14px;margin:6px 0}
.badge{display:inline-block;padding:2px 8px;border-radius:999px;font-size:13px;font-weight:600;color:#fff;margin-right:6px}
.knop{display:inline-block;margin:14px 8px 0 0;padding:10px 16px;border-radius:8px;background:#2b6cff;color:#fff;text-decoration:none;font-weight:600}
.knop.sec{background:#333;color:#e6e6e6}
ul{margin:8px 0;padding-left:18px}li{color:#cfcfcf}
h1{font-size:21px;margin:6px 0}
</style></head><body><div class="wrap">
"#,
    );
    h
}

fn badge(tekst: &str, kleur: &str) -> String {
    format!(r#"<span class="badge" style="background:{}">{}</span>"#, kleur, esc(tekst))
}

fn discipline_kleur(d: &str) -> &'static str {
    match d {
        "ambulance" => "#d9a400",
        "brandweer" => "#d83a2e",
        "politie" => "#2b6cff",
        "knrm" => "#00a3a3",
        _ => "#777",
    }
}

fn melding_blok(m: &Melding) -> String {
    let mut s = String::new();
    s.push_str("<p class=\"meta\">");
    if !m.discipline.is_empty() && m.discipline != "onbekend" {
        s.push_str(&badge(&m.discipline, discipline_kleur(&m.discipline)));
    }
    if let Some(p) = prio_label(m.prio) {
        s.push_str(&badge(p, "#555"));
    }
    s.push_str(&esc(&tijd_nl(&m.tijd)));
    s.push_str("</p>");
    s.push_str(&format!("<div class=\"tekst\">{}</div>", esc(&m.tekst)));
    if !m.eenheden.is_empty() {
        s.push_str("<ul>");
        for e in &m.eenheden {
            s.push_str(&format!("<li>{}</li>", esc(&e.kort())));
        }
        s.push_str("</ul>");
    }
    s
}

fn tijd_nl(rfc: &str) -> String {
    use chrono::{DateTime, Local};
    DateTime::parse_from_rfc3339(rfc).map(|t| t.with_timezone(&Local).format("%d-%m-%Y %H:%M").to_string()).unwrap_or_else(|_| rfc.to_string())
}

/// HTML voor een losse melding.
pub fn pagina_melding(m: &Melding, base: &str) -> String {
    let canon = format!("{base}/melding/{}", m.id);
    let afb = m.locatie.as_ref().map(|_| format!("{base}/melding/{}/kaart.png", m.id));
    let mut h = kop(&titel(m), &beschrijving(m), &canon, afb.as_deref());
    h.push_str(&format!("<h1>{}</h1>", esc(&titel(m))));
    if let Some(l) = &m.locatie {
        if !l.naam.is_empty() {
            h.push_str(&format!("<p class=\"meta\">📍 {}</p>", esc(&l.naam)));
        }
    }
    if let Some(afb) = &afb {
        h.push_str(&format!("<img class=\"kaart\" src=\"{}\" alt=\"kaart\" width=\"{KAART_B}\" height=\"{KAART_H}\">", esc(afb)));
    }
    h.push_str(&melding_blok(m));
    if let Some(b) = &m.bundel {
        if m.bundel_n.unwrap_or(0) >= 2 {
            h.push_str(&format!("<a class=\"knop sec\" href=\"{base}/incident/{}\">🔗 Heel het incident ({} meldingen)</a>", esc(b), m.bundel_n.unwrap_or(0)));
        }
    }
    h.push_str(&format!("<a class=\"knop\" href=\"{base}/app/#melding={}\">Open in de kaart →</a>", esc(&m.id)));
    h.push_str(&format!("<a class=\"knop sec\" href=\"{base}/\">Alle live meldingen</a>"));
    h.push_str(voet());
    h
}

/// HTML voor een incident (bundel): tijdlijn van meldingen.
pub fn pagina_incident(id: &str, meldingen: &[Melding], base: &str) -> String {
    let nieuwste = meldingen.iter().max_by(|a, b| a.tijd.cmp(&b.tijd));
    let canon = format!("{base}/incident/{id}");
    let (titel_s, beschr, afb) = match nieuwste {
        Some(m) => {
            let t = format!("{} ({} meldingen)", titel(m), meldingen.len());
            let afb = m.locatie.as_ref().map(|_| format!("{base}/incident/{id}/kaart.png"));
            (t, beschrijving(m), afb)
        }
        None => ("P2000 · incident".into(), "Onbekend incident".into(), None),
    };
    let mut h = kop(&titel_s, &beschr, &canon, afb.as_deref());
    h.push_str(&format!("<h1>{}</h1>", esc(&titel_s)));
    if let Some(afb) = &afb {
        h.push_str(&format!("<img class=\"kaart\" src=\"{}\" alt=\"kaart\" width=\"{KAART_B}\" height=\"{KAART_H}\">", esc(afb)));
    }
    // Oudste eerst (tijdlijn)
    let mut gesorteerd: Vec<&Melding> = meldingen.iter().collect();
    gesorteerd.sort_by(|a, b| a.tijd.cmp(&b.tijd));
    for m in gesorteerd {
        h.push_str(&melding_blok(m));
    }
    h.push_str(&format!("<a class=\"knop\" href=\"{base}/app/#incident={id}\">Open in de kaart →</a>"));
    h.push_str(&format!("<a class=\"knop sec\" href=\"{base}/\">Alle live meldingen</a>"));
    h.push_str(voet());
    h
}

pub fn niet_gevonden(base: &str) -> String {
    let mut h = kop("P2000 · niet gevonden", "Deze melding bestaat niet (meer).", base, None);
    h.push_str("<h1>Niet gevonden</h1><p>Deze melding is er niet (meer) — meldingen worden na 90 dagen verwijderd.</p>");
    h.push_str(&format!("<a class=\"knop\" href=\"{base}/\">Alle live meldingen</a>"));
    h.push_str(voet());
    h
}

fn voet() -> &'static str {
    r#"<p class="meta" style="margin-top:20px">Live P2000-ontvanger in Sneek · kaart: Kadaster/PDOK (BRT) · open data</p></div></body></html>"#
}

/// RSS 2.0-feed van meldingen (voor wie ze in een eigen lezer/systeem wil, naast de API). `label` beschrijft
/// het filter (bijv. "Friesland"); elk item linkt naar de deelpagina.
pub fn rss(meldingen: &[Melding], base: &str, label: &str, soort: RssTitel) -> String {
    use chrono::DateTime;
    let nu = chrono::Utc::now().to_rfc2822();
    let titel = if label.is_empty() { "P2000 live".to_string() } else { format!("P2000 — {label}") };
    let mut items = String::new();
    for m in meldingen {
        let link = format!("{base}/melding/{}", m.id);
        let pubdate = DateTime::parse_from_rfc3339(&m.tijd).map(|t| t.to_rfc2822()).unwrap_or_default();
        // Met een bekende plek: kaartplaatje als <img> in de (HTML-)beschrijving, plus media:content/enclosure
        // voor lezers die daar een miniatuur van maken.
        let afb = plek(m).map(|_| format!("{base}/melding/{}/kaart.png", m.id));
        let (inhoud, media) = match &afb {
            Some(a) => (
                format!(
                    "<p><img src=\"{a}\" width=\"{KAART_B}\" height=\"{KAART_H}\" alt=\"Kaart van de locatie\"></p><p>{d}</p>",
                    a = esc(a),
                    d = esc(&beschrijving(m)),
                ),
                format!(
                    "<enclosure url=\"{a}\" length=\"0\" type=\"image/png\"/><media:content url=\"{a}\" medium=\"image\" type=\"image/png\" width=\"{KAART_B}\" height=\"{KAART_H}\"/>",
                    a = esc(a),
                ),
            ),
            None => (esc(&beschrijving(m)), String::new()),
        };
        items.push_str(&format!(
            "<item><title>{t}</title><link>{l}</link><guid isPermaLink=\"true\">{l}</guid><pubDate>{p}</pubDate><description>{d}</description>{media}</item>",
            t = esc(&titel_rss(m, soort)),
            l = esc(&link),
            p = esc(&pubdate),
            d = esc(&inhoud),
        ));
    }
    format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<rss version=\"2.0\" xmlns:atom=\"http://www.w3.org/2005/Atom\" xmlns:media=\"http://search.yahoo.com/mrss/\"><channel>\n",
            "<title>{t}</title>\n<link>{base}</link>\n",
            "<atom:link href=\"{base}/api/rss\" rel=\"self\" type=\"application/rss+xml\"/>\n",
            "<description>Live P2000-meldingen uit de eigen ontvanger</description>\n<language>nl</language>\n",
            "<lastBuildDate>{nu}</lastBuildDate>\n{items}</channel></rss>\n"
        ),
        t = esc(&titel),
        base = esc(base),
        nu = nu,
        items = items,
    )
}

/// Wat er in de titel van een RSS-item komt (`?titel=` op `/api/rss`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RssTitel {
    /// Kop (discipline + prio + plaats) gevolgd door de volledige tekst — standaard.
    Volledig,
    /// Alleen de meldingstekst.
    Tekst,
    /// Alleen de kop (discipline + prio + plaats).
    Kort,
}

impl RssTitel {
    /// Uit de queryparameter; onbekend of leeg → `Volledig`.
    pub fn van(s: Option<&str>) -> Self {
        match s.map(|s| s.trim().to_lowercase()).as_deref() {
            Some("tekst" | "inhoud") => RssTitel::Tekst,
            Some("kort" | "kop") => RssTitel::Kort,
            _ => RssTitel::Volledig,
        }
    }
}

/// Titel voor een RSS-item. Standaard discipline + prio + plaats, gevolgd door de melding-tekst zelf,
/// zodat de hele melding al in de titel te lezen is (sommige lezers tonen enkel de titel).
fn titel_rss(m: &Melding, soort: RssTitel) -> String {
    let tekst = m.tekst.trim();
    let kop = titel(m);
    if tekst.is_empty() {
        return kop;
    }
    match soort {
        RssTitel::Tekst => tekst.to_string(),
        RssTitel::Kort if kop != "P2000 · Melding" => kop,
        // Geen dubbele info: is de kop alleen de generieke fallback, toon dan enkel de tekst.
        _ if kop == "P2000 · Melding" => format!("P2000 · {tekst}"),
        _ => format!("{kop} — {tekst}"),
    }
}

// ---- Kaart-voorbeeldplaatje (PDOK BRT-tegels) ----

fn tegel_cache() -> &'static Mutex<HashMap<String, Vec<u8>>> {
    static C: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn tegel(z: u32, x: u32, y: u32) -> Result<Vec<u8>> {
    let sleutel = format!("{z}/{x}/{y}");
    if let Some(b) = tegel_cache().lock().unwrap().get(&sleutel) {
        return Ok(b.clone());
    }
    let url = format!("https://service.pdok.nl/brt/achtergrondkaart/wmts/v2_0/standaard/EPSG:3857/{z}/{x}/{y}.png");
    let uit = tokio::process::Command::new("nice")
        .args(["-n", "10", "curl", "-s", "-m", "15", "-A", "p2000-web (homelab)", &url])
        .output()
        .await?;
    if !uit.status.success() || uit.stdout.is_empty() {
        return Err(anyhow!("tegel {sleutel}: curl {}", uit.status));
    }
    let bytes = uit.stdout;
    let mut c = tegel_cache().lock().unwrap();
    if c.len() > 400 {
        c.clear();
    }
    c.insert(sleutel, bytes.clone());
    Ok(bytes)
}

/// Wereldpixel (256 px/tegel) van (lat, lon) op zoomniveau `z`.
fn wereldpixel(lat: f64, lon: f64, z: u32) -> (f64, f64) {
    let n = (1u32 << z) as f64 * 256.0;
    let r = lat.to_radians();
    ((lon + 180.0) / 360.0 * n, (1.0 - (r.tan() + 1.0 / r.cos()).ln() / PI) / 2.0 * n)
}

/// Lijnen van een straat: lijst van lijnstukken, elk als [(lat, lon), …].
type Lijnen = Vec<Vec<(f64, f64)>>;

fn straat_cache() -> &'static Mutex<HashMap<String, Option<Lijnen>>> {
    static C: OnceLock<Mutex<HashMap<String, Option<Lijnen>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Straatnaam uit PDOK's weergavenaam: `Kleiweg 12A, 3045PM Rotterdam` / `Kleiweg, Rotterdam` → `Kleiweg`.
fn straatnaam(naam: &str) -> Option<String> {
    let deel = naam.split(',').next()?.trim();
    let mut woorden: Vec<&str> = deel.split_whitespace().collect();
    // Huisnummer (PDOK plakt de toevoeging eraan: "12A", "12-2") achteraan weghalen; "1e Hoogstraat" blijft heel.
    while woorden.len() > 1 && woorden.last().is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit())) {
        woorden.pop();
    }
    let s = woorden.join(" ");
    (!s.is_empty()).then_some(s)
}

/// `MULTILINESTRING((lon lat,…),(…))` of `LINESTRING(lon lat,…)` → lijnen in (lat, lon).
fn lijnen_wkt(wkt: &str) -> Option<Lijnen> {
    let binnen = wkt.trim().strip_prefix("MULTILINESTRING").or_else(|| wkt.trim().strip_prefix("LINESTRING"))?;
    let mut uit = Vec::new();
    for stuk in binnen.split(')') {
        let stuk = stuk.trim_start_matches([',', ' ', '(']);
        if stuk.is_empty() {
            continue;
        }
        let lijn: Vec<(f64, f64)> = stuk
            .split(',')
            .filter_map(|p| {
                let (lon, lat) = p.trim().split_once(' ')?;
                Some((lat.parse().ok()?, lon.parse().ok()?))
            })
            .collect();
        if lijn.len() >= 2 {
            uit.push(lijn);
        }
    }
    (!uit.is_empty()).then_some(uit)
}

/// De straat van een locatie (adres, postcode of weg) als lijnen, via PDOK Locatieserver; in het geheugen gecachet.
async fn straat(l: &Locatie) -> Option<Lijnen> {
    if !matches!(l.precisie.as_str(), "adres" | "weg" | "postcode") || l.woonplaats.is_empty() {
        return None;
    }
    let naam = straatnaam(&l.naam)?;
    let sleutel = format!("{}|{}", naam.to_lowercase(), l.woonplaats.to_lowercase());
    if let Some(c) = straat_cache().lock().unwrap().get(&sleutel) {
        return c.clone();
    }
    let enc = |t: &str| -> String {
        t.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect()
    };
    let url = format!(
        "https://api.pdok.nl/bzk/locatieserver/search/v3_1/free?rows=5&fq=type:weg&fl=straatnaam,woonplaatsnaam,geometrie_ll&q={}",
        enc(&format!("{naam} {}", l.woonplaats))
    );
    let uit = tokio::process::Command::new("nice")
        .args(["-n", "10", "curl", "-s", "-m", "15", "-A", "p2000-web (homelab)", &url])
        .output()
        .await
        .ok()?;
    if !uit.status.success() {
        return None; // niet cachen: volgende keer opnieuw proberen
    }
    let v: serde_json::Value = serde_json::from_slice(&uit.stdout).ok()?;
    let gelijk = |a: &serde_json::Value, b: &str| a.as_str().is_some_and(|a| a.eq_ignore_ascii_case(b));
    let lijnen = v["response"]["docs"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|d| gelijk(&d["straatnaam"], &naam) && gelijk(&d["woonplaatsnaam"], &l.woonplaats))
        .and_then(|d| lijnen_wkt(d["geometrie_ll"].as_str()?));
    let mut c = straat_cache().lock().unwrap();
    if c.len() > 2000 {
        c.clear();
    }
    c.insert(sleutel, lijnen.clone());
    lijnen
}

/// Map voor gerenderde kaartplaatjes (`P2000WEB_KAART_CACHE`, standaard `/var/cache/p2000-web/kaart`).
fn kaart_map() -> std::path::PathBuf {
    std::env::var_os("P2000WEB_KAART_CACHE").map(Into::into).unwrap_or_else(|| "/var/cache/p2000-web/kaart".into())
}

/// Zo lang blijft een gerenderd plaatje op schijf staan.
const KAART_BEWAAR: std::time::Duration = std::time::Duration::from_secs(14 * 24 * 3600);

/// Sleutel = alles van de locatie waar het plaatje van afhangt (+ versie van de tekenwijze), zodat meldingen
/// op dezelfde plek één plaatje delen. FNV-1a: stabiel over builds heen (anders dan `DefaultHasher`).
fn kaart_sleutel(l: &Locatie) -> String {
    let s = format!("v2|{:.6}|{:.6}|{}|{}|{}", l.lat, l.lon, l.precisie, l.naam, l.woonplaats);
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Kaartplaatje uit de schijfcache, anders renderen en wegschrijven. Ruimt af en toe oude plaatjes op.
pub async fn kaart_png_gecachet(l: &Locatie) -> Result<Vec<u8>> {
    let map = kaart_map();
    let pad = map.join(format!("{}.png", kaart_sleutel(l)));
    if let Ok(b) = tokio::fs::read(&pad).await {
        return Ok(b);
    }
    let png = kaart_png(l).await?;
    let tmp = pad.with_extension("tmp");
    let schrijf = async {
        tokio::fs::create_dir_all(&map).await?;
        tokio::fs::write(&tmp, &png).await?;
        tokio::fs::rename(&tmp, &pad).await
    };
    if let Err(e) = schrijf.await {
        tracing::warn!("kaartcache {}: {e}", pad.display());
    }
    static TELLER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if TELLER.fetch_add(1, std::sync::atomic::Ordering::Relaxed).is_multiple_of(200) {
        tokio::task::spawn_blocking(move || opruimen(&map));
    }
    Ok(png)
}

fn opruimen(map: &std::path::Path) {
    let Ok(lijst) = std::fs::read_dir(map) else { return };
    let mut weg = 0;
    for e in lijst.flatten() {
        let oud = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d > KAART_BEWAAR);
        if oud && std::fs::remove_file(e.path()).is_ok() {
            weg += 1;
        }
    }
    if weg > 0 {
        tracing::info!("kaartcache: {weg} oude plaatjes opgeruimd");
    }
}

/// Stelt een kaartplaatje (`KAART_B`×`KAART_H`) samen rond de locatie. Is de straat bekend, dan wordt die hele
/// straat ingekleurd (en zo ver ingezoomd als past); anders een stip op de plek. PNG-bytes.
pub async fn kaart_png(l: &Locatie) -> Result<Vec<u8>> {
    let lijnen = straat(l).await;
    // Zoom: zo ver mogelijk (max 17) zolang de straat rond het midden in beeld past; zonder straat ZOOM.
    let zoom = match &lijnen {
        Some(lijnen) => (ZOOM..=17)
            .rev()
            .find(|&z| {
                let (cx, cy) = wereldpixel(l.lat, l.lon, z);
                lijnen.iter().flatten().all(|&(la, lo)| {
                    let (x, y) = wereldpixel(la, lo, z);
                    (x - cx).abs() < KAART_B as f64 / 2.0 - 30.0 && (y - cy).abs() < KAART_H as f64 / 2.0 - 30.0
                })
            })
            .unwrap_or(ZOOM),
        None => ZOOM,
    };
    let (px, py) = wereldpixel(l.lat, l.lon, zoom);
    let tl_x = px - KAART_B as f64 / 2.0;
    let tl_y = py - KAART_H as f64 / 2.0;
    let max = (1u32 << zoom).saturating_sub(1);

    let tx0 = (tl_x / 256.0).floor() as i64;
    let ty0 = (tl_y / 256.0).floor() as i64;
    let tx1 = ((tl_x + KAART_B as f64) / 256.0).floor() as i64;
    let ty1 = ((tl_y + KAART_H as f64) / 256.0).floor() as i64;

    let mut canvas = RgbaImage::from_pixel(KAART_B, KAART_H, image::Rgba([225, 228, 230, 255]));
    for tx in tx0..=tx1 {
        for ty in ty0..=ty1 {
            if tx < 0 || ty < 0 || tx as u32 > max || ty as u32 > max {
                continue;
            }
            let bytes = match tegel(zoom, tx as u32, ty as u32).await {
                Ok(b) => b,
                Err(e) => {
                    tracing::debug!("tegel overslaan: {e:#}");
                    continue;
                }
            };
            let Ok(img) = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?.decode() else {
                continue;
            };
            let dx = (tx as f64 * 256.0 - tl_x) as i64;
            let dy = (ty as f64 * 256.0 - tl_y) as i64;
            image::imageops::overlay(&mut canvas, &img.to_rgba8(), dx, dy);
        }
    }
    match &lijnen {
        Some(lijnen) => {
            let pix: Vec<Vec<(f64, f64)>> = lijnen
                .iter()
                .map(|lijn| lijn.iter().map(|&(la, lo)| { let (x, y) = wereldpixel(la, lo, zoom); (x - tl_x, y - tl_y) }).collect())
                .collect();
            // Eerst een witte rand onder alle lijnen, dan het rood erover (zo lopen kruisingen netjes door).
            for lijn in &pix {
                lijn_tekenen(&mut canvas, lijn, 9, image::Rgba([255, 255, 255, 255]));
            }
            for lijn in &pix {
                lijn_tekenen(&mut canvas, lijn, 6, image::Rgba([216, 58, 46, 255]));
            }
        }
        None => stip(&mut canvas, (KAART_B / 2) as i32, (KAART_H / 2) as i32),
    }
    let mut uit = Vec::new();
    image::codecs::png::PngEncoder::new(&mut uit)
        .write_image(&canvas, KAART_B, KAART_H, image::ExtendedColorType::Rgba8)
        .map_err(|e| anyhow!("png: {e}"))?;
    Ok(uit)
}

/// Dikke lijn (straal `r` px) langs de punten, door om de halve pixel een schijfje te stempelen.
fn lijn_tekenen(img: &mut RgbaImage, punten: &[(f64, f64)], r: i32, kleur: image::Rgba<u8>) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let mut schijf = |cx: i32, cy: i32| {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r {
                    let (x, y) = (cx + dx, cy + dy);
                    if x >= 0 && y >= 0 && x < w && y < h {
                        img.put_pixel(x as u32, y as u32, kleur);
                    }
                }
            }
        }
    };
    for p in punten.windows(2) {
        let ((x0, y0), (x1, y1)) = (p[0], p[1]);
        let stappen = ((x1 - x0).hypot(y1 - y0) * 2.0).ceil().max(1.0) as i32;
        let mut vorige = (i32::MIN, i32::MIN);
        for i in 0..=stappen {
            let t = i as f64 / stappen as f64;
            let q = ((x0 + (x1 - x0) * t).round() as i32, (y0 + (y1 - y0) * t).round() as i32);
            // Stukken ver buiten beeld overslaan (lange straten)
            if q != vorige && q.0 > -r && q.1 > -r && q.0 < w + r && q.1 < h + r {
                schijf(q.0, q.1);
            }
            vorige = q;
        }
    }
}

/// Rode stip met witte rand midden op de plek.
fn stip(img: &mut RgbaImage, cx: i32, cy: i32) {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let teken = |img: &mut RgbaImage, r: i32, kleur: image::Rgba<u8>| {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx * dx + dy * dy <= r * r {
                    let (x, y) = (cx + dx, cy + dy);
                    if x >= 0 && y >= 0 && x < w && y < h {
                        img.put_pixel(x as u32, y as u32, kleur);
                    }
                }
            }
        }
    };
    teken(img, 11, image::Rgba([255, 255, 255, 255]));
    teken(img, 8, image::Rgba([216, 58, 46, 255]));
}

/// Plek van een melding of incident voor het kaartplaatje.
pub fn plek(m: &Melding) -> Option<(f64, f64)> {
    m.locatie.as_ref().map(|l: &Locatie| (l.lat, l.lon))
}

/// Locatie van een melding voor het kaartplaatje.
pub fn locatie(m: &Melding) -> Option<Locatie> {
    m.locatie.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straatnaam_uit_weergavenaam() {
        assert_eq!(straatnaam("Kleiweg 12A, 3045PM Rotterdam").as_deref(), Some("Kleiweg"));
        assert_eq!(straatnaam("Van Hogendorpstraat, Den Helder").as_deref(), Some("Van Hogendorpstraat"));
        assert_eq!(straatnaam("1e Hoogstraat 4, Sneek").as_deref(), Some("1e Hoogstraat"));
    }

    #[test]
    fn wkt_naar_lijnen() {
        let l = lijnen_wkt("MULTILINESTRING((4.76626 52.95478,4.76787 52.95445),(4.76576 52.95492,4.7661 52.95481))").unwrap();
        assert_eq!(l.len(), 2);
        assert_eq!(l[0][0], (52.95478, 4.76626));
        assert_eq!(lijnen_wkt("LINESTRING(5 52,6 53)").unwrap()[0].len(), 2);
    }
}

