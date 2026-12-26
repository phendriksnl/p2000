//! Lichte caching-proxy voor publieke verkeers- en weerwaarschuwingsfeeds:
//! - `/api/verkeer`: files en wegwerkzaamheden (ANWB publieke incidentfeed, 2 min gecachet).
//! - `/api/waarschuwingen`: KNMI weerwaarschuwingen (polygonen, optioneel via `KNMI_API_KEY`, 10 min gecachet).
//!
//! Gebruikt `curl` zoals de rest van `p2000-web` (geen TLS-crate op musl).

use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::Mutex;
use tracing::warn;

const ANWB_URL: &str = "https://api.anwb.nl/routing/v1/incidents/incidents-desktop";
const KNMI_BASE: &str = "https://api.dataplatform.knmi.nl/open-data/v1/datasets/KNMI-public-weather-warnings/versions/1.0/files";

#[derive(Debug, Clone, Serialize)]
pub struct VerkeerPunt {
    pub weg: String,
    pub categorie: String,
    pub van: String,
    pub naar: String,
    pub afstand_m: u64,
    pub vertraging_s: u64,
    pub reden: String,
    pub lat: f64,
    pub lon: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tot_lat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tot_lon: Option<f64>,
    /// Gedecodeerde weg-polyline (`[lat, lon]`-paren) voor exacte weergave langs de snelweg.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub punten: Vec<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Waarschuwing {
    pub kleur: String,
    pub fenomeen: String,
    pub gebied: String,
    pub tekst: String,
    /// Lijst van ringen; elke ring is een lijst `[lat, lon]`-punten.
    pub ringen: Vec<Vec<[f64; 2]>>,
}

#[derive(Default)]
pub struct ExternCache {
    verkeer: Mutex<Option<(Instant, Vec<VerkeerPunt>)>>,
    waarschuwingen: Mutex<Option<(Instant, Vec<Waarschuwing>)>>,
}

async fn curl_get(url: &str, extra_header: Option<(&str, &str)>) -> anyhow::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("curl");
    cmd.args(["-sSL", "--max-time", "12", "-A", "p2000-web/1.0"]);
    if let Some((k, v)) = extra_header {
        cmd.args(["-H", &format!("{k}: {v}")]);
    }
    let out = cmd.arg(url).output().await?;
    if !out.status.success() {
        anyhow::bail!("curl exit {}", out.status);
    }
    Ok(out.stdout)
}

/// Decodeert een Google Encoded Polyline (`1e-5` graad nauwkeurigheid) naar `[lat, lon]`-paren.
pub fn decode_polyline(s: &str) -> Vec<[f64; 2]> {
    let b = s.as_bytes();
    let mut i = 0;
    let (mut lat, mut lon) = (0i64, 0i64);
    let mut uit = Vec::new();
    let mut next_val = |idx: &mut usize| -> Option<i64> {
        let (mut res, mut shift) = (0i64, 0u32);
        loop {
            let byte = (*b.get(*idx)? as i64).checked_sub(63)?;
            *idx += 1;
            res |= (byte & 0x1f) << shift;
            shift += 5;
            if byte < 0x20 {
                return Some(if (res & 1) != 0 { !(res >> 1) } else { res >> 1 });
            }
            if shift > 60 {
                return None;
            }
        }
    };
    while i < b.len() {
        let (Some(dl), Some(do_)) = (next_val(&mut i), next_val(&mut i)) else { break };
        lat += dl;
        lon += do_;
        uit.push([lat as f64 / 1e5, lon as f64 / 1e5]);
    }
    uit
}

pub fn parse_anwb(body: &[u8]) -> Vec<VerkeerPunt> {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return Vec::new() };
    let mut uit = Vec::new();
    let Some(roads) = v["roads"].as_array() else { return uit };
    for r in roads {
        let Some(segs) = r["segments"].as_array() else { continue };
        for s in segs {
            for cat in ["jams", "roadworks"] {
                let Some(items) = s[cat].as_array() else { continue };
                for it in items {
                    let Some(lat) = it["fromLoc"]["lat"].as_f64() else { continue };
                    let Some(lon) = it["fromLoc"]["lon"].as_f64() else { continue };
                    let tot_lat = it["toLoc"]["lat"].as_f64();
                    let tot_lon = it["toLoc"]["lon"].as_f64();
                    let reden = it["reason"]
                        .as_str()
                        .or_else(|| it["events"][0]["text"].as_str())
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let punten = it["polyline"].as_str().map(decode_polyline).unwrap_or_default();
                    uit.push(VerkeerPunt {
                        weg: it["road"].as_str().or_else(|| r["road"].as_str()).unwrap_or("").to_string(),
                        categorie: cat.to_string(),
                        van: it["from"].as_str().unwrap_or("").to_string(),
                        naar: it["to"].as_str().unwrap_or("").to_string(),
                        afstand_m: it["distance"].as_u64().unwrap_or(0),
                        vertraging_s: it["delay"].as_u64().unwrap_or(0),
                        reden,
                        lat,
                        lon,
                        tot_lat,
                        tot_lon,
                        punten,
                    });
                }
            }
        }
    }
    uit
}

pub async fn verkeer(cache: &ExternCache) -> Vec<VerkeerPunt> {
    if let Some((t, v)) = cache.verkeer.lock().await.as_ref() {
        if t.elapsed() < Duration::from_secs(120) {
            return v.clone();
        }
    }
    match curl_get(ANWB_URL, None).await {
        Ok(bytes) => {
            let punten = parse_anwb(&bytes);
            *cache.verkeer.lock().await = Some((Instant::now(), punten.clone()));
            punten
        }
        Err(e) => {
            warn!("verkeer ophalen: {e:#}");
            cache.verkeer.lock().await.as_ref().map(|(_, v)| v.clone()).unwrap_or_default()
        }
    }
}

fn pak_ringen(area: &Value) -> Vec<Vec<[f64; 2]>> {
    let mut uit = Vec::new();
    let typ = area["type"].as_str().unwrap_or("");
    let duw_ring = |ring: &Value, uit: &mut Vec<Vec<[f64; 2]>>| {
        let Some(arr) = ring.as_array() else { return };
        // GeoJSON: [lon, lat] -> onze app gebruikt [lat, lon]
        let pts: Vec<[f64; 2]> = arr
            .iter()
            .filter_map(|p| Some([p[1].as_f64()?, p[0].as_f64()?]))
            .collect();
        if pts.len() >= 3 {
            uit.push(pts);
        }
    };
    match typ {
        "Polygon" => {
            if let Some(outer) = area["coordinates"].get(0) {
                duw_ring(outer, &mut uit);
            }
        }
        "MultiPolygon" => {
            if let Some(polys) = area["coordinates"].as_array() {
                for poly in polys {
                    if let Some(outer) = poly.get(0) {
                        duw_ring(outer, &mut uit);
                    }
                }
            }
        }
        _ => {}
    }
    uit
}

pub fn parse_knmi_warnings(body: &[u8]) -> Vec<Waarschuwing> {
    let Ok(v) = serde_json::from_slice::<Value>(body) else { return Vec::new() };
    let mut uit = Vec::new();
    let Some(sets) = v["warning_sets"].as_array().or_else(|| v["warningSets"].as_array()) else {
        return uit;
    };
    for ws in sets {
        let op = ws["operational_status"].as_str().unwrap_or("Actual");
        let st = ws["status"].as_str().unwrap_or("active");
        if !op.eq_ignore_ascii_case("Actual") || !st.eq_ignore_ascii_case("active") {
            continue;
        }
        let fenomeen = ws["phenomenon"].as_str().unwrap_or("Weer").to_string();
        let tekst = ws["texts"]["nl"]["description"]
            .as_str()
            .or_else(|| ws["texts"]["nl"]["headline"].as_str())
            .unwrap_or("")
            .to_string();
        let Some(parts) = ws["parts"].as_array() else { continue };
        for part in parts {
            let pst = part["status"].as_str().unwrap_or("active");
            if !pst.eq_ignore_ascii_case("active") {
                continue;
            }
            let kleur = part["color"].as_str().unwrap_or("yellow").to_string();
            let gebied = part["area_description"]["nl"]
                .as_str()
                .or_else(|| part["area description"]["nl"].as_str())
                .unwrap_or("Nederland")
                .to_string();
            let ringen = pak_ringen(&part["area"]);
            if !ringen.is_empty() {
                uit.push(Waarschuwing { kleur, fenomeen: fenomeen.clone(), gebied, tekst: tekst.clone(), ringen });
            }
        }
    }
    uit
}

pub async fn waarschuwingen(cache: &ExternCache, api_key: Option<&str>) -> Vec<Waarschuwing> {
    let Some(key) = api_key.filter(|k| !k.trim().is_empty()) else {
        return Vec::new();
    };
    if let Some((t, v)) = cache.waarschuwingen.lock().await.as_ref() {
        if t.elapsed() < Duration::from_secs(600) {
            return v.clone();
        }
    }
    let list_url = format!("{KNMI_BASE}?maxKeys=1&sorting=desc&orderBy=created");
    let res: anyhow::Result<Vec<Waarschuwing>> = async {
        let raw = curl_get(&list_url, Some(("Authorization", key))).await?;
        let v: Value = serde_json::from_slice(&raw)?;
        let fname = v["files"][0]["filename"].as_str().ok_or_else(|| anyhow::anyhow!("geen KNMI-bestand"))?;
        let dl_meta_url = format!("{KNMI_BASE}/{fname}/url");
        let meta_raw = curl_get(&dl_meta_url, Some(("Authorization", key))).await?;
        let meta: Value = serde_json::from_slice(&meta_raw)?;
        let signed = meta["temporaryDownloadUrl"].as_str().ok_or_else(|| anyhow::anyhow!("geen download-url"))?;
        let body = curl_get(signed, None).await?;
        Ok(parse_knmi_warnings(&body))
    }
    .await;
    match res {
        Ok(w) => {
            *cache.waarschuwingen.lock().await = Some((Instant::now(), w.clone()));
            w
        }
        Err(e) => {
            warn!("KNMI waarschuwingen: {e:#}");
            cache.waarschuwingen.lock().await.as_ref().map(|(_, v)| v.clone()).unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_polyline_werkt() {
        // Standaard Google Polyline-voorbeeld: (38.5, -120.2), (40.7, -120.95), (43.252, -126.453)
        let pts = decode_polyline("_p~iF~ps|U_ulLnnqC_mqNvxq`@");
        assert_eq!(pts.len(), 3);
        assert!((pts[0][0] - 38.5).abs() < 1e-4 && (pts[0][1] + 120.2).abs() < 1e-4);
        assert!((pts[2][0] - 43.252).abs() < 1e-4 && (pts[2][1] + 126.453).abs() < 1e-4);
    }

    #[test]
    fn parse_anwb_werkt() {
        let sample = br#"{"roads":[{"road":"A2","segments":[{"jams":[{"road":"A2","from":"X","to":"Y","fromLoc":{"lat":52.0,"lon":5.0},"toLoc":{"lat":52.1,"lon":5.1},"distance":2000,"delay":180,"reason":"Ongeval"}]}]}]}"#;
        let v = parse_anwb(sample);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].weg.as_str(), v[0].categorie.as_str(), v[0].vertraging_s), ("A2", "jams", 180));
    }

    #[test]
    fn parse_knmi_filtert_test() {
        let sample = br#"{"warning_sets":[
          {"operational_status":"Test","status":"active","phenomenon":"Wind","parts":[{"status":"active","color":"red","area":{"type":"Polygon","coordinates":[[[4.0,52.0],[5.0,52.0],[5.0,53.0],[4.0,52.0]]]}}]},
          {"operational_status":"Actual","status":"active","phenomenon":"Wind","texts":{"nl":{"description":"Zware windstoten"}},"parts":[{"status":"active","color":"yellow","area description":{"nl":"Kust"},"area":{"type":"Polygon","coordinates":[[[4.0,52.0],[5.0,52.0],[5.0,53.0],[4.0,52.0]]]}}]}
        ]}"#;
        let w = parse_knmi_warnings(sample);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].kleur, "yellow");
        assert_eq!(w[0].ringen[0][0], [52.0, 4.0]);
    }
}
