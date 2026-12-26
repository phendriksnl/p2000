//! Uitgaande webhooks: POST elke passende (verrijkte) melding naar externe URL's (Home Assistant, MQTT-bridge,
//! Telegram/Discord via een relay, …). Per webhook geldt hetzelfde filter als bij de push: regio's, disciplines,
//! minimale prioriteit, vrije tekst, te volgen capcodes en "altijd bij opschaling".
//!
//! Config (niet in git): `P2000WEB_WEBHOOKS` = pad naar een JSON-array, bijv.:
//! ```json
//! [ { "url": "http://homeassistant.local:8123/api/webhook/p2000", "regios": [2], "opschaling": true },
//!   { "url": "https://voorbeeld/telegram", "capcodes": [120101], "prio": 1 } ]
//! ```
//! De POST-body is `{ "melding": <verrijkte melding>, "url": "/#melding=<id>", "opschaling": <label|null> }`.

use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Deserialize)]
pub struct Webhook {
    pub url: String,
    #[serde(default)]
    pub regios: Vec<u8>,
    #[serde(default)]
    pub disciplines: Vec<String>,
    #[serde(default = "drie")]
    pub prio: u8,
    #[serde(default)]
    pub tekst: String,
    #[serde(default)]
    pub capcodes: Vec<u32>,
    #[serde(default = "waar")]
    pub opschaling: bool,
}
fn drie() -> u8 {
    3
}
fn waar() -> bool {
    true
}

/// Leest de webhooks uit het pad in `P2000WEB_WEBHOOKS`; lege lijst als die ontbreekt of niet klopt.
pub fn uit_env() -> Vec<Webhook> {
    let Some(pad) = std::env::var("P2000WEB_WEBHOOKS").ok().filter(|s| !s.trim().is_empty()) else {
        return Vec::new();
    };
    // Geen bestand = geen webhooks ingesteld; stil overslaan (de env mag altijd gezet staan).
    if !std::path::Path::new(&pad).exists() {
        return Vec::new();
    }
    match std::fs::read(&pad).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Vec<Webhook>>(&b).map_err(|e| e.to_string())) {
        Ok(mut ws) => {
            for w in &mut ws {
                w.disciplines = w.disciplines.iter().map(|d| d.to_lowercase()).collect();
                w.tekst = w.tekst.trim().to_lowercase();
            }
            tracing::info!("webhooks: {} geladen uit {pad}", ws.len());
            ws
        }
        Err(e) => {
            tracing::warn!("webhooks uit ({pad}): {e}");
            Vec::new()
        }
    }
}

fn prio_nummer(p: &str) -> u8 {
    match p {
        "high" => 1,
        "medium" => 2,
        _ => 3,
    }
}

/// POST elke passende melding naar de webhooks (fire-and-forget via curl). Geeft het aantal verstuurde terug.
pub fn verstuur(webhooks: &[Webhook], melding: &Value) -> usize {
    if webhooks.is_empty() {
        return 0;
    }
    let discipline = melding["discipline"].as_str().unwrap_or("");
    let prio_n = prio_nummer(melding["prio"].as_str().unwrap_or(""));
    let regio = melding["regio"].as_i64();
    let plek = melding["gemeente"].as_str().filter(|s| !s.is_empty()).or_else(|| melding["plek"].as_str()).unwrap_or("");
    let id = melding["id"].as_str().unwrap_or("");
    let tekst = melding["tekst"].as_str().unwrap_or("");
    let opsch = p2000_model::opschaling(tekst);
    let caps: Vec<u32> = melding["capcodes"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64().map(|n| n as u32)).collect()).unwrap_or_default();
    let hooiberg = format!("{} {} {} {}", tekst, plek, melding["plaats"].as_str().unwrap_or(""), melding["straat"].as_str().unwrap_or("")).to_lowercase();

    let mut n = 0;
    for w in webhooks {
        let filter = prio_n <= w.prio
            && (w.regios.is_empty() || regio.is_some_and(|r| w.regios.contains(&(r as u8))))
            && (w.disciplines.is_empty() || w.disciplines.iter().any(|d| d == discipline))
            && (w.tekst.is_empty() || hooiberg.contains(&w.tekst));
        let volgt = !w.capcodes.is_empty() && caps.iter().any(|c| w.capcodes.contains(c));
        let groot = w.opschaling && opsch.is_some();
        if !(filter || volgt || groot) {
            continue;
        }
        let body = json!({ "melding": melding, "url": format!("/#melding={id}"), "opschaling": opsch }).to_string();
        let url = w.url.clone();
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let mut kind = match tokio::process::Command::new("curl")
                .args(["-s", "-o", "/dev/null", "-m", "10", "-X", "POST", "-H", "Content-Type: application/json", "--data-binary", "@-", &url])
                .stdin(std::process::Stdio::piped())
                .spawn()
            {
                Ok(k) => k,
                Err(e) => {
                    tracing::warn!("webhook {url}: {e}");
                    return;
                }
            };
            if let Some(mut stdin) = kind.stdin.take() {
                let _ = stdin.write_all(body.as_bytes()).await;
            }
            if let Err(e) = kind.wait().await {
                tracing::warn!("webhook {url}: {e}");
            }
        });
        n += 1;
    }
    n
}
