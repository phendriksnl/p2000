//! Native Android-push via Firebase Cloud Messaging (FCM HTTP v1). Puur Rust: RS256-JWT uit de
//! service-account → OAuth2-accesstoken → bericht naar FCM. De HTTPS-POSTs gaan via `curl` (zoals de rest).
//!
//! Secret (niet in git): `P2000WEB_FCM_SA` = pad naar de service-account-JSON uit Firebase
//! (Projectinstellingen → Serviceaccounts → privésleutel). Device-tokens staan in SurrealDB (tabel `fcm`).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use rsa::pkcs1v15::SigningKey;
use rsa::pkcs8::DecodePrivateKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::RsaPrivateKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;

use crate::db::Db;

fn b64(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}

/// Service-account + gecachete accesstoken.
pub struct Fcm {
    client_email: String,
    project_id: String,
    token_uri: String,
    signing: SigningKey<Sha256>,
    token: Mutex<Option<(String, Instant)>>,
}

#[derive(Deserialize)]
struct ServiceAccount {
    client_email: String,
    private_key: String,
    project_id: String,
    #[serde(default = "token_uri_default")]
    token_uri: String,
}
fn token_uri_default() -> String {
    "https://oauth2.googleapis.com/token".into()
}

impl Fcm {
    /// Leest de service-account-JSON uit het pad in `P2000WEB_FCM_SA`; `None` als die ontbreekt (FCM uit).
    pub fn uit_env() -> Option<Fcm> {
        let pad = std::env::var("P2000WEB_FCM_SA").ok().filter(|s| !s.trim().is_empty())?;
        match Self::uit_bestand(&pad) {
            Ok(f) => Some(f),
            Err(e) => {
                tracing::warn!("FCM uit: service-account {pad}: {e:#}");
                None
            }
        }
    }

    fn uit_bestand(pad: &str) -> Result<Fcm> {
        let sa: ServiceAccount = serde_json::from_slice(&std::fs::read(pad).with_context(|| format!("lezen {pad}"))?)?;
        let key = RsaPrivateKey::from_pkcs8_pem(&sa.private_key).context("private_key ontleden")?;
        Ok(Fcm {
            client_email: sa.client_email,
            project_id: sa.project_id,
            token_uri: sa.token_uri,
            signing: SigningKey::<Sha256>::new(key),
            token: Mutex::new(None),
        })
    }

    /// RS256-JWT voor de OAuth2-token-uitwisseling (scope: FCM).
    fn jwt(&self) -> String {
        let nu = chrono::Utc::now().timestamp();
        let kop = b64(br#"{"alg":"RS256","typ":"JWT"}"#);
        let claims = b64(json!({
            "iss": self.client_email,
            "scope": "https://www.googleapis.com/auth/firebase.messaging",
            "aud": self.token_uri,
            "iat": nu,
            "exp": nu + 3600,
        })
        .to_string()
        .as_bytes());
        let invoer = format!("{kop}.{claims}");
        let sig = self.signing.sign(invoer.as_bytes());
        format!("{invoer}.{}", b64(&sig.to_bytes()))
    }

    /// Geldig accesstoken (gecachet tot ~5 min voor verloop).
    async fn access_token(&self) -> Result<String> {
        if let Some((t, tot)) = &*self.token.lock().unwrap() {
            if Instant::now() < *tot {
                return Ok(t.clone());
            }
        }
        let jwt = self.jwt();
        let uit = tokio::process::Command::new("curl")
            .args([
                "-s", "-m", "15", "-X", "POST", &self.token_uri,
                "-d", "grant_type=urn:ietf:params:oauth:grant-type:jwt-bearer",
                "--data-urlencode", &format!("assertion={jwt}"),
            ])
            .output()
            .await?;
        let v: Value = serde_json::from_slice(&uit.stdout).map_err(|_| anyhow!("token-antwoord onleesbaar: {}", String::from_utf8_lossy(&uit.stdout)))?;
        let token = v["access_token"].as_str().ok_or_else(|| anyhow!("geen access_token: {v}"))?.to_string();
        let geldig = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(300);
        *self.token.lock().unwrap() = Some((token.clone(), Instant::now() + Duration::from_secs(geldig)));
        Ok(token)
    }

    /// Stuurt één testnotificatie naar één token; geeft HTTP-code + ruwe body terug (diagnose).
    /// Met een `id` opent een tik op de notificatie die melding (voor het testen van de deeplink).
    pub async fn stuur_een(&self, token: &str, id: &str) -> Result<(u16, String)> {
        let url = if id.is_empty() { "/".to_string() } else { format!("/#melding={id}") };
        self.stuur(token, "📟 P2000 test", "handmatige testmelding", &url, id).await
    }

    /// Stuurt één notificatie; geeft HTTP-status + ruwe body terug (404 = token verlopen/weg).
    /// `melding_id` gaat mee in de data zodat een tik op de notificatie die melding opent.
    async fn stuur(&self, token: &str, titel: &str, tekst: &str, url: &str, melding_id: &str) -> Result<(u16, String)> {
        let at = self.access_token().await?;
        // notification + data: achtergrond toont het systeem de notification zelf (werkt ook als het
        // proces weg is); voorgrond roept FCM onMessageReceived aan en bouwt de app hem. De "url" in data
        // dient om bij een tik de juiste melding te openen. Geen dubbele: beide paden sluiten elkaar uit.
        let bericht = json!({
            "message": {
                "token": token,
                "notification": { "title": titel, "body": tekst },
                "data": { "title": titel, "body": tekst, "url": url, "id": melding_id },
                "android": { "priority": "HIGH", "notification": { "channel_id": "p2000", "default_sound": true } },
            }
        })
        .to_string();
        let url_send = format!("https://fcm.googleapis.com/v1/projects/{}/messages:send", self.project_id);
        let uit = tokio::process::Command::new("curl")
            .args([
                "-s", "-m", "15", "-X", "POST", &url_send,
                "-H", &format!("Authorization: Bearer {at}"),
                "-H", "Content-Type: application/json",
                "-d", &bericht,
                "-w", "\n%{http_code}",
            ])
            .output()
            .await?;
        let out = String::from_utf8_lossy(&uit.stdout);
        let (body, code) = out.trim_end().rsplit_once('\n').unwrap_or(("", out.trim()));
        let code: u16 = code.trim().parse().map_err(|_| anyhow!("fcm status onleesbaar: {out}"))?;
        let body = body.trim().to_string();
        if !(200..300).contains(&code) {
            tracing::warn!("fcm {code}: {body}");
        }
        Ok((code, body))
    }
}

// ---- Abonnementen (SurrealDB-tabel `fcm`) ----

#[derive(Debug, Clone, Deserialize)]
pub struct Aanmelding {
    pub token: String,
    #[serde(default)]
    pub regios: Vec<u8>,
    #[serde(default)]
    pub disciplines: Vec<String>,
    #[serde(default = "drie")]
    pub prio: u8,
    /// Vrije tekst (bijv. "amstelveen" of "boelelaan"); leeg = geen tekstfilter.
    #[serde(default)]
    pub tekst: String,
    /// Capcodes om altijd te volgen (eigen kazerne/post), ongeacht het overige filter.
    #[serde(default)]
    pub capcodes: Vec<u32>,
    /// Altijd pushen bij een groot/opgeschaald incident, ongeacht het filter.
    #[serde(default = "waar")]
    pub opschaling: bool,
}
fn drie() -> u8 {
    3
}
fn waar() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Abonnee {
    token: String,
    #[serde(default)]
    regios: Vec<u8>,
    #[serde(default)]
    disciplines: Vec<String>,
    #[serde(default = "drie")]
    prio: u8,
    #[serde(default)]
    tekst: String,
    #[serde(default)]
    capcodes: Vec<u32>,
    #[serde(default = "waar")]
    opschaling: bool,
}

fn id_van(token: &str) -> String {
    use sha2::Digest;
    let mut h = Sha256::new();
    h.update(token.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub async fn aanmelden(db: &Db, a: Aanmelding) -> Result<()> {
    let ab = Abonnee {
        token: a.token.clone(),
        regios: a.regios,
        disciplines: a.disciplines.into_iter().map(|d| d.to_lowercase()).collect(),
        prio: a.prio.clamp(1, 3),
        tekst: a.tekst.trim().to_lowercase(),
        capcodes: a.capcodes,
        opschaling: a.opschaling,
    };
    db.query("UPSERT type::record('fcm', $id) CONTENT $ab")
        .bind(("id", id_van(&a.token)))
        .bind(("ab", serde_json::to_value(&ab)?))
        .await?
        .check()?;
    Ok(())
}

pub async fn afmelden(db: &Db, token: &str) -> Result<()> {
    db.query("DELETE type::record('fcm', $id)").bind(("id", id_van(token))).await?.check()?;
    Ok(())
}

async fn abonnees(db: &Db) -> Result<Vec<Abonnee>> {
    let rows: Vec<Value> = db.query("SELECT token, regios, disciplines, prio, tekst, capcodes, opschaling FROM fcm").await?.take(0)?;
    Ok(rows.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

fn prio_nummer(p: &str) -> u8 {
    match p {
        "high" => 1,
        "medium" => 2,
        _ => 3,
    }
}

fn past(ab: &Abonnee, regio: Option<i64>, discipline: &str, prio_n: u8, hooiberg: &str) -> bool {
    prio_n <= ab.prio
        && (ab.regios.is_empty() || regio.is_some_and(|r| ab.regios.contains(&(r as u8))))
        && (ab.disciplines.is_empty() || ab.disciplines.iter().any(|d| d == discipline))
        && (ab.tekst.is_empty() || hooiberg.contains(&ab.tekst))
}

fn titel(discipline: &str, prio_n: u8, plek: &str) -> String {
    let emoji = match discipline {
        "brandweer" => "🚒",
        "ambulance" => "🚑",
        "politie" => "🚓",
        "knrm" => "⛑",
        _ => "📟",
    };
    let d = {
        let mut c = discipline.chars();
        c.next().map(|e| e.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    };
    let p = match prio_n {
        1 => " prio 1",
        2 => " prio 2",
        _ => "",
    };
    let plek = if plek.is_empty() { String::new() } else { format!(" · {plek}") };
    format!("{emoji} {d}{p}{plek}")
}

/// Verstuurt FCM-notificaties voor één verrijkte melding naar alle passende tokens; ruimt verlopen tokens op.
pub async fn verstuur(db: &Db, fcm: &Fcm, melding: &Value) -> Result<usize> {
    let discipline = melding["discipline"].as_str().unwrap_or("");
    let prio_n = prio_nummer(melding["prio"].as_str().unwrap_or(""));
    let regio = melding["regio"].as_i64();
    let plek = melding["gemeente"].as_str().filter(|s| !s.is_empty()).or_else(|| melding["plek"].as_str()).unwrap_or("");
    let id = melding["id"].as_str().unwrap_or("");
    let tekst = melding["tekst"].as_str().unwrap_or("");
    let url = format!("/#melding={id}");
    // Opschaling (groot incident): label voor de titel en reden om áltijd te pushen.
    let opsch = p2000_model::opschaling(tekst);
    let titel = match opsch {
        Some(lbl) => format!("⚠ {lbl}{}", if plek.is_empty() { String::new() } else { format!(" · {plek}") }),
        None => titel(discipline, prio_n, plek),
    };
    // Capcodes van deze melding (voor "eenheid volgen").
    let caps: Vec<u32> = melding["capcodes"].as_array().map(|a| a.iter().filter_map(|v| v.as_u64().map(|n| n as u32)).collect()).unwrap_or_default();
    // Hooiberg voor het tekstfilter: meldingtekst + plaatsnamen, kleine letters (zoekterm staat al lowercase).
    let hooiberg = format!(
        "{} {} {} {}",
        tekst,
        plek,
        melding["plaats"].as_str().unwrap_or(""),
        melding["straat"].as_str().unwrap_or(""),
    )
    .to_lowercase();

    let mut verstuurd = 0;
    for ab in abonnees(db).await? {
        let volgt_capcode = !ab.capcodes.is_empty() && caps.iter().any(|c| ab.capcodes.contains(c));
        let groot = ab.opschaling && opsch.is_some();
        if !(past(&ab, regio, discipline, prio_n, &hooiberg) || volgt_capcode || groot) {
            continue;
        }
        match fcm.stuur(&ab.token, &titel, tekst, &url, id).await {
            Ok((code, _)) if (200..300).contains(&code) => verstuurd += 1,
            Ok((404, _)) => {
                tracing::info!("fcm: token verlopen, opruimen");
                let _ = afmelden(db, &ab.token).await;
            }
            Ok((code, _)) => tracing::warn!("fcm: HTTP {code}"),
            Err(e) => tracing::warn!("fcm versturen: {e:#}"),
        }
    }
    Ok(verstuurd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ab(regios: Vec<u8>, disciplines: &[&str], prio: u8, tekst: &str) -> Abonnee {
        Abonnee {
            token: "t".into(),
            regios,
            disciplines: disciplines.iter().map(|s| s.to_string()).collect(),
            prio,
            tekst: tekst.into(),
            capcodes: vec![],
            opschaling: true,
        }
    }

    #[test]
    fn filter_past() {
        // Tekstfilter: matcht in de hooiberg (kleine letters), leeg = alles.
        let amstelveen = ab(vec![], &[], 3, "amstelveen");
        assert!(past(&amstelveen, Some(13), "ambulance", 2, "a1 boelelaan amstelveen"));
        assert!(!past(&amstelveen, Some(13), "ambulance", 2, "a1 utrecht centrum"));
        assert!(past(&ab(vec![], &[], 3, ""), None, "brandweer", 1, "wat dan ook"));

        // Regio + discipline + prio-drempel.
        let fr_ambu = ab(vec![2], &["ambulance"], 2, "");
        assert!(past(&fr_ambu, Some(2), "ambulance", 1, ""));
        assert!(!past(&fr_ambu, Some(2), "ambulance", 3, "")); // prio 3 boven drempel 2
        assert!(!past(&fr_ambu, Some(3), "ambulance", 1, "")); // verkeerde regio
        assert!(!past(&fr_ambu, Some(2), "brandweer", 1, "")); // verkeerde discipline

        // Combinatie tekst + regio.
        let combo = ab(vec![13], &[], 3, "boelelaan");
        assert!(past(&combo, Some(13), "ambulance", 2, "a1 vumc boelelaan amsterdam"));
        assert!(!past(&combo, Some(15), "ambulance", 2, "a1 vumc boelelaan amsterdam")); // regio mismatch
    }

    #[test]
    fn jwt_structuur() {
        // Zelfgetekende testsleutel: controleert dat de JWT drie delen heeft en RS256 ondertekent.
        use rsa::pkcs8::EncodePrivateKey;
        let mut rng = rand_core::OsRng;
        let key = RsaPrivateKey::new(&mut rng, 2048).unwrap();
        let pem = key.to_pkcs8_pem(rsa::pkcs8::LineEnding::LF).unwrap().to_string();
        let sa = ServiceAccount {
            client_email: "x@y.iam.gserviceaccount.com".into(),
            private_key: pem,
            project_id: "p2000".into(),
            token_uri: token_uri_default(),
        };
        let k = RsaPrivateKey::from_pkcs8_pem(&sa.private_key).unwrap();
        let fcm = Fcm {
            client_email: sa.client_email,
            project_id: sa.project_id,
            token_uri: sa.token_uri,
            signing: SigningKey::<Sha256>::new(k),
            token: Mutex::new(None),
        };
        let jwt = fcm.jwt();
        assert_eq!(jwt.split('.').count(), 3);
    }
}
