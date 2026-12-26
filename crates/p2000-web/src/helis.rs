//! Helikopters boven Nederland via ADS-B (adsb.lol, open data, ODbL): elke 20 s één opvraging (curl, lage
//! prioriteit), alleen rotorcraft; naar alle browsers via `/api/live` en op te vragen via `/api/helikopters`.

use std::sync::Arc;
use std::time::Duration;

use p2000_model::api::{Heli, LiveEvent};
use serde_json::Value;
use tokio::sync::{broadcast, watch};
use tracing::debug;

/// Midden van Nederland en straal in zeemijlen (dekt het hele land en de randen).
const URL: &str = "https://api.adsb.lol/v2/point/52.2/5.4/170";
/// ICAO-types van helikopters die bij hulpdiensten in en rond Nederland vliegen (naast categorie A7 = rotorcraft).
const TYPES: [&str; 10] = ["EC35", "EC45", "H135", "H145", "EC30", "EC55", "A139", "A169", "AS65", "S92"];

fn naar_heli(a: &Value) -> Option<Heli> {
    let soort = a["t"].as_str().unwrap_or_default().to_string();
    if a["category"].as_str() != Some("A7") && !TYPES.contains(&soort.as_str()) {
        return None;
    }
    Some(Heli {
        hex: a["hex"].as_str()?.to_string(),
        callsign: a["flight"].as_str().unwrap_or_default().trim().to_string(),
        registratie: a["r"].as_str().unwrap_or_default().to_string(),
        soort,
        lat: a["lat"].as_f64()?,
        lon: a["lon"].as_f64()?,
        hoogte_ft: a["alt_baro"].as_f64().map(|h| h as f32),
        koers: a["track"].as_f64().map(|k| k as f32),
        snelheid_kn: a["gs"].as_f64().map(|s| s as f32),
    })
}

async fn ophalen() -> anyhow::Result<Vec<Heli>> {
    let uit = tokio::process::Command::new("nice")
        .args(["-n", "10", "curl", "-s", "-m", "15", "-A", "p2000-web (homelab)", URL])
        .output()
        .await?;
    let v: Value = serde_json::from_slice(&uit.stdout)?;
    Ok(v["ac"].as_array().map(|a| a.iter().filter_map(naar_heli).collect()).unwrap_or_default())
}

pub async fn volgen(laatste: watch::Sender<Vec<Heli>>, live: broadcast::Sender<Arc<str>>) {
    let mut t = tokio::time::interval(Duration::from_secs(20));
    loop {
        t.tick().await;
        match ophalen().await {
            Ok(lijst) => {
                laatste.send_replace(lijst.clone());
                if let Ok(j) = serde_json::to_string(&LiveEvent::Helikopters { lijst }) {
                    let _ = live.send(Arc::<str>::from(j));
                }
            }
            Err(e) => debug!("helikopters: {e:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn alleen_helikopters() {
        let heli = serde_json::json!({"hex":"3c6a5b","flight":"HUMMEL2 ","r":"D-HNWS","t":"EC45","category":"A7","lat":52.1,"lon":6.9,"alt_baro":2000,"track":80.5,"gs":120.0});
        let vlieg = serde_json::json!({"hex":"484506","flight":"KLM123","t":"B738","category":"A3","lat":52.3,"lon":4.7});
        let h = super::naar_heli(&heli).unwrap();
        assert_eq!((h.naam(), h.soort.as_str(), h.hoogte_ft), ("HUMMEL2", "EC45", Some(2000.0)));
        assert!(super::naar_heli(&vlieg).is_none());
    }
}
