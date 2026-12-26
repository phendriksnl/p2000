//! Web Push (RFC 8030/8291/8292): notificaties naar de telefoon van bezoekers die zich aanmelden, ook als
//! de app dicht is. De versleuteling (RFC 8291, `aes128gcm` uit RFC 8188) en de VAPID-JWT (ES256) zijn puur
//! Rust (RustCrypto) — geen TLS-bibliotheek nodig; de HTTPS-POST naar de pushdienst gaat via `curl`.
//!
//! - Sleutelpaar (VAPID): privé-scalar in `P2000WEB_VAPID_PRIV` (base64url, 32 bytes). Genereren:
//!   `p2000-web --vapid-genereer` (print PRIV en PUB). De publieke sleutel staat op `GET /api/push/sleutel`
//!   en gebruikt de browser als `applicationServerKey`.
//! - Abonnementen staan in SurrealDB (tabel `push`, id = sha256 van de endpoint). Elk abonnement heeft een
//!   filter: veiligheidsregio's (leeg = heel NL), disciplines (leeg = alle) en een minimale prioriteit.
//! - Trigger: dezelfde verrijkte meldingen die naar Home Assistant gaan (`geo::lokaliseren`); per abonnee dat
//!   erbij past, een versleutelde notificatie.

use aes_gcm::aead::Aead;
use aes_gcm::{Aes128Gcm, KeyInit, Nonce};
use anyhow::{anyhow, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hkdf::Hkdf;
use p256::ecdsa::{signature::Signer, Signature, SigningKey};
use p256::SecretKey;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::db::Db;

fn b64(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}
fn ontb64(s: &str) -> Result<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s.trim()).map_err(|e| anyhow!("base64url: {e}"))
}

// ---- RFC 8291 payload-versleuteling (aes128gcm, één record) ----

/// Versleutelt `plaintext` voor een abonnee (`ua_pub` = p256dh 65 bytes, `auth` = 16 bytes) met een gegeven
/// efemere sleutel en salt. Geeft het complete `aes128gcm`-bericht (header + ciphertext). Zie RFC 8291 §3-4.
fn versleutel_met(ua_pub: &[u8], auth: &[u8], plaintext: &[u8], eph: &SecretKey, salt: &[u8; 16]) -> Result<Vec<u8>> {
    let ua = p256::PublicKey::from_sec1_bytes(ua_pub).context("p256dh ontleden")?;
    let eph_pub = eph.public_key().to_sec1_bytes(); // 65 bytes, ongecomprimeerd
    let gedeeld = p256::ecdh::diffie_hellman(eph.to_nonzero_scalar(), ua.as_affine());
    let ecdh = gedeeld.raw_secret_bytes();

    // IKM = HKDF(salt=auth, ikm=ecdh, info="WebPush: info\0" || ua_pub || eph_pub), 32 bytes
    let mut key_info = Vec::with_capacity(13 + 1 + 65 + 65);
    key_info.extend_from_slice(b"WebPush: info\0");
    key_info.extend_from_slice(ua_pub);
    key_info.extend_from_slice(&eph_pub);
    let mut ikm = [0u8; 32];
    Hkdf::<Sha256>::new(Some(auth), ecdh).expand(&key_info, &mut ikm).map_err(|e| anyhow!("hkdf ikm: {e}"))?;

    // CEK en NONCE uit de 16-byte salt (RFC 8188)
    let hk = Hkdf::<Sha256>::new(Some(salt), &ikm);
    let mut cek = [0u8; 16];
    let mut nonce = [0u8; 12];
    hk.expand(b"Content-Encoding: aes128gcm\0", &mut cek).map_err(|e| anyhow!("hkdf cek: {e}"))?;
    hk.expand(b"Content-Encoding: nonce\0", &mut nonce).map_err(|e| anyhow!("hkdf nonce: {e}"))?;

    // Eén record: data || 0x02 (laatste-record-scheidingsteken), dan AES-128-GCM (lege AAD)
    let mut rec = plaintext.to_vec();
    rec.push(0x02);
    let ct = Aes128Gcm::new_from_slice(&cek)
        .map_err(|e| anyhow!("aes sleutel: {e}"))?
        .encrypt(Nonce::from_slice(&nonce), rec.as_ref())
        .map_err(|e| anyhow!("aes-gcm: {e}"))?;

    // Header: salt(16) || rs(4 BE) || idlen(1) || keyid(eph_pub, 65)
    let mut body = Vec::with_capacity(86 + ct.len());
    body.extend_from_slice(salt);
    body.extend_from_slice(&4096u32.to_be_bytes());
    body.push(eph_pub.len() as u8);
    body.extend_from_slice(&eph_pub);
    body.extend_from_slice(&ct);
    Ok(body)
}

/// Zoals [`versleutel_met`], met een verse efemere sleutel en salt.
fn versleutel(ua_pub: &[u8], auth: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    use rand_core::RngCore;
    let eph = SecretKey::random(&mut rand_core::OsRng);
    let mut salt = [0u8; 16];
    rand_core::OsRng.fill_bytes(&mut salt);
    versleutel_met(ua_pub, auth, plaintext, &eph, &salt)
}

// ---- VAPID (RFC 8292): ondertekende JWT per pushdienst ----

#[derive(Clone)]
pub struct Vapid {
    signing: SigningKey,
    /// Publieke sleutel (65 bytes, ongecomprimeerd) als base64url — `applicationServerKey` + `k=` in de header.
    pub publiek_b64: String,
    /// `sub`-claim: contact voor de pushdienst (geen e-mail nodig; de site-URL mag).
    subject: String,
}

impl Vapid {
    /// Leest de privé-scalar uit `P2000WEB_VAPID_PRIV`; `None` als die ontbreekt (push staat dan uit).
    pub fn uit_env() -> Option<Vapid> {
        let priv_b64 = std::env::var("P2000WEB_VAPID_PRIV").ok().filter(|s| !s.trim().is_empty())?;
        let scalar = ontb64(&priv_b64).ok()?;
        let signing = SigningKey::from_slice(&scalar).ok()?;
        let publiek = p256::ecdsa::VerifyingKey::from(&signing).to_encoded_point(false);
        let subject = std::env::var("P2000WEB_VAPID_SUB").unwrap_or_else(|_| "https://p2000.barfu.nl".into());
        Some(Vapid { signing, publiek_b64: b64(publiek.as_bytes()), subject })
    }

    /// Genereert een nieuw sleutelpaar en print het (voor `--vapid-genereer`).
    pub fn genereer() -> (String, String) {
        let s = SecretKey::random(&mut rand_core::OsRng);
        (b64(&s.to_bytes()), b64(&s.public_key().to_sec1_bytes()))
    }

    /// ES256-JWT voor pushdienst `aud` (de origin van de endpoint), ~12 uur geldig.
    fn jwt(&self, aud: &str) -> Result<String> {
        let kop = b64(br#"{"typ":"JWT","alg":"ES256"}"#);
        let exp = chrono::Utc::now().timestamp() + 12 * 3600;
        let claims = b64(json!({ "aud": aud, "exp": exp, "sub": self.subject }).to_string().as_bytes());
        let invoer = format!("{kop}.{claims}");
        let sig: Signature = self.signing.sign(invoer.as_bytes());
        Ok(format!("{invoer}.{}", b64(&sig.to_bytes())))
    }
}

// ---- Abonnementen (SurrealDB-tabel `push`) ----

/// Wat de browser doorgeeft bij het aanmelden.
#[derive(Debug, Clone, Deserialize)]
pub struct Aanmelding {
    pub endpoint: String,
    /// `keys.p256dh` en `keys.auth` (base64url) uit `PushSubscription`.
    pub p256dh: String,
    pub auth: String,
    #[serde(default)]
    pub regios: Vec<u8>,
    #[serde(default)]
    pub disciplines: Vec<String>,
    /// Minimale prioriteit: 1 = alleen prio 1, 2 = prio 1-2, 3 = alles.
    #[serde(default = "drie")]
    pub prio: u8,
    /// Vrije tekst (bijv. "amstelveen" of "boelelaan"); leeg = geen tekstfilter.
    #[serde(default)]
    pub tekst: String,
    /// Capcodes om altijd te volgen, ongeacht het overige filter.
    #[serde(default)]
    pub capcodes: Vec<u32>,
    /// Altijd pushen bij een groot/opgeschaald incident.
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
    endpoint: String,
    p256dh: String,
    auth: String,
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

fn id_van(endpoint: &str) -> String {
    let mut h = Sha256::new();
    h.update(endpoint.as_bytes());
    hex(&h.finalize())
}
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub async fn aanmelden(db: &Db, a: Aanmelding) -> Result<()> {
    let id = id_van(&a.endpoint);
    let ab = Abonnee {
        endpoint: a.endpoint,
        p256dh: a.p256dh,
        auth: a.auth,
        regios: a.regios,
        disciplines: a.disciplines.into_iter().map(|d| d.to_lowercase()).collect(),
        prio: a.prio.clamp(1, 3),
        tekst: a.tekst.trim().to_lowercase(),
        capcodes: a.capcodes,
        opschaling: a.opschaling,
    };
    db.query("UPSERT type::record('push', $id) CONTENT $ab")
        .bind(("id", id))
        .bind(("ab", serde_json::to_value(&ab)?))
        .await?
        .check()?;
    Ok(())
}

pub async fn afmelden(db: &Db, endpoint: &str) -> Result<()> {
    db.query("DELETE type::record('push', $id)").bind(("id", id_van(endpoint))).await?.check()?;
    Ok(())
}

async fn abonnees(db: &Db) -> Result<Vec<Abonnee>> {
    let rows: Vec<Value> = db.query("SELECT endpoint, p256dh, auth, regios, disciplines, prio, tekst, capcodes, opschaling FROM push").await?.take(0)?;
    Ok(rows.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect())
}

// ---- Matchen en versturen ----

fn prio_nummer(p: &str) -> u8 {
    match p {
        "high" => 1,
        "medium" => 2,
        _ => 3,
    }
}

fn past(ab: &Abonnee, regio: Option<i64>, discipline: &str, prio_n: u8, hooiberg: &str) -> bool {
    if prio_n > ab.prio {
        return false;
    }
    if !ab.regios.is_empty() && !regio.is_some_and(|r| ab.regios.contains(&(r as u8))) {
        return false;
    }
    if !ab.disciplines.is_empty() && !ab.disciplines.iter().any(|d| d == discipline) {
        return false;
    }
    if !ab.tekst.is_empty() && !hooiberg.contains(&ab.tekst) {
        return false;
    }
    true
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

/// Verstuurt notificaties voor één verrijkte melding (JSON uit `geo::lokaliseren`) naar alle passende abonnees.
/// Verlopen abonnementen (404/410) worden opgeruimd. Geeft het aantal verstuurde notificaties terug.
pub async fn verstuur(db: &Db, vapid: &Vapid, melding: &Value) -> Result<usize> {
    let discipline = melding["discipline"].as_str().unwrap_or("");
    let prio_n = prio_nummer(melding["prio"].as_str().unwrap_or(""));
    let regio = melding["regio"].as_i64();
    let plek = melding["gemeente"].as_str().filter(|s| !s.is_empty()).or_else(|| melding["plek"].as_str()).unwrap_or("");
    let id = melding["id"].as_str().unwrap_or("");
    let tekst = melding["tekst"].as_str().unwrap_or("");

    // Opschaling (groot incident): label voor de titel en reden om áltijd te pushen.
    let opsch = p2000_model::opschaling(tekst);
    let titel = match opsch {
        Some(lbl) => format!("⚠ {lbl}{}", if plek.is_empty() { String::new() } else { format!(" · {plek}") }),
        None => titel(discipline, prio_n, plek),
    };
    let payload = json!({
        "titel": titel,
        "tekst": tekst,
        "url": format!("/#melding={id}"),
    })
    .to_string();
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

    use futures_util::StreamExt;
    let abs = abonnees(db).await?;
    let mut taken = Vec::new();
    for ab in abs {
        let volgt_capcode = !ab.capcodes.is_empty() && caps.iter().any(|c| ab.capcodes.contains(c));
        let groot = ab.opschaling && opsch.is_some();
        if !(past(&ab, regio, discipline, prio_n, &hooiberg) || volgt_capcode || groot) {
            continue;
        }
        let (Ok(ua_pub), Ok(auth)) = (ontb64(&ab.p256dh), ontb64(&ab.auth)) else { continue };
        let body = match versleutel(&ua_pub, &auth, payload.as_bytes()) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("push versleutelen: {e:#}");
                continue;
            }
        };
        let aud = origin(&ab.endpoint);
        let jwt = vapid.jwt(&aud)?;
        taken.push((ab.endpoint, aud, jwt, body));
    }
    let vapid_pub = vapid.publiek_b64.as_str();
    let resultaten: Vec<(String, String, Result<u16>)> = futures_util::stream::iter(taken)
        .map(|(endpoint, aud, jwt, body)| async move {
            let res = post(&endpoint, &jwt, vapid_pub, &body).await;
            (endpoint, aud, res)
        })
        .buffer_unordered(8)
        .collect()
        .await;
    let mut verstuurd = 0;
    for (endpoint, aud, res) in resultaten {
        match res {
            Ok(code) if (200..300).contains(&code) => verstuurd += 1,
            Ok(404 | 410) => {
                tracing::info!("push: abonnement verlopen, opruimen");
                let _ = afmelden(db, &endpoint).await;
            }
            Ok(code) => tracing::warn!("push: {code} van {aud}"),
            Err(e) => tracing::warn!("push versturen: {e:#}"),
        }
    }
    Ok(verstuurd)
}

fn origin(url: &str) -> String {
    // scheme://host, zonder pad
    let Some((schema, rest)) = url.split_once("://") else { return url.to_string() };
    let host = rest.split('/').next().unwrap_or(rest);
    format!("{schema}://{host}")
}

/// POST van het versleutelde bericht naar de pushdienst via `curl`; geeft de HTTP-status terug.
async fn post(endpoint: &str, jwt: &str, vapid_pub: &str, body: &[u8]) -> Result<u16> {
    use tokio::io::AsyncWriteExt;
    let mut kind = tokio::process::Command::new("curl")
        .args([
            "-s", "-m", "20", "-X", "POST",
            "-H", "TTL: 86400",
            "-H", "Content-Encoding: aes128gcm",
            "-H", "Content-Type: application/octet-stream",
            "-H", "Urgency: normal",
            "-H", &format!("Authorization: vapid t={jwt},k={vapid_pub}"),
            "--data-binary", "@-",
            "-o", "/dev/null", "-w", "%{http_code}",
            endpoint,
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    kind.stdin.take().context("geen stdin")?.write_all(body).await?;
    let uit = kind.wait_with_output().await?;
    String::from_utf8_lossy(&uit.stdout).trim().parse::<u16>().map_err(|_| anyhow!("curl status onleesbaar"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 8291 §5 + Appendix A: vaste efemere sleutel en salt -> exact bericht.
    #[test]
    fn rfc8291_voorbeeld() {
        let auth = ontb64("BTBZMqHH6r4Tts7J_aSIgg").unwrap();
        let ua_pub = ontb64("BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4").unwrap();
        let eph = SecretKey::from_slice(&ontb64("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw").unwrap()).unwrap();
        let salt: [u8; 16] = ontb64("DGv6ra1nlYgDCS1FRnbzlw").unwrap().try_into().unwrap();

        // De efemere publieke sleutel moet overeenkomen met as_public uit de RFC
        assert_eq!(b64(&eph.public_key().to_sec1_bytes()), "BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8");

        let body = versleutel_met(&ua_pub, &auth, b"When I grow up, I want to be a watermelon", &eph, &salt).unwrap();
        assert_eq!(
            b64(&body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    #[test]
    fn matchen() {
        let ab = Abonnee {
            endpoint: "x".into(), p256dh: "x".into(), auth: "x".into(),
            regios: vec![2], disciplines: vec!["brandweer".into()], prio: 2, tekst: String::new(),
            capcodes: vec![], opschaling: true,
        };
        assert!(past(&ab, Some(2), "brandweer", 1, ""));
        assert!(!past(&ab, Some(2), "brandweer", 3, "")); // prio 3 > abonnement-max 2
        assert!(!past(&ab, Some(5), "brandweer", 1, "")); // andere regio
        assert!(!past(&ab, Some(2), "ambulance", 1, "")); // andere discipline
        let overal = Abonnee { regios: vec![], disciplines: vec![], prio: 3, ..ab };
        assert!(past(&overal, None, "politie", 3, ""));
        // Tekstfilter
        let tekstab = Abonnee { regios: vec![], disciplines: vec![], prio: 3, tekst: "amstelveen".into(), ..overal };
        assert!(past(&tekstab, None, "ambulance", 2, "a1 boelelaan amstelveen"));
        assert!(!past(&tekstab, None, "ambulance", 2, "a1 utrecht"));
    }
}
