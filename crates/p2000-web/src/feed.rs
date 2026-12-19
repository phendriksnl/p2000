//! Feed-proxy voor de wallboard-ticker: haalt een externe RSS/Atom-feed op (server-side, dus geen CORS in de
//! browser) en geeft de nieuwste titels terug. Simpele tekst-ontleding; genoeg voor een ticker.
//!
//! SSRF-beperking: alleen http(s) naar publieke hosts; loopback/private/link-local adressen worden geweigerd.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;

// In-memory cache van opgehaalde afbeeldingen (deelt over alle clients; voorkomt steeds opnieuw ophalen).
type ImgCache = Mutex<HashMap<String, (Instant, Vec<u8>, &'static str)>>;
static IMG_CACHE: OnceLock<ImgCache> = OnceLock::new();
const IMG_TTL: Duration = Duration::from_secs(900); // 15 min
const IMG_MAX: usize = 150;

#[derive(Serialize)]
pub struct Item {
    pub titel: String,
    pub bron: String,
    #[serde(default)]
    pub inhoud: String,
    #[serde(default)]
    pub afbeelding: String,
}

/// Mag deze URL opgehaald worden? Alleen http(s) naar een niet-interne host.
pub fn veilig(url: &str) -> bool {
    let rest = match url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")) {
        Some(r) => r,
        None => return false,
    };
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    if host.is_empty() || host == "localhost" || host.ends_with(".local") || host.ends_with(".internal") {
        return false;
    }
    // Private/loopback/link-local IPv4 en IPv6-loopback.
    if host == "::1" || host.starts_with("127.") || host.starts_with("10.") || host.starts_with("192.168.") || host.starts_with("169.254.") || host.starts_with("::") {
        return false;
    }
    if let Some(tweede) = host.strip_prefix("172.").and_then(|r| r.split('.').next()).and_then(|n| n.parse::<u8>().ok()) {
        if (16..=31).contains(&tweede) {
            return false;
        }
    }
    true
}

fn ontsnap(s: &str) -> String {
    s.replace("<![CDATA[", "")
        .replace("]]>", "")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&#38;", "&")
        .trim()
        .to_string()
}

/// Eerste `<tag ...>…</tag>` in een stuk XML (eerste van een lijst tagnamen die voorkomt).
fn eerste_tag(xml: &str, tags: &[&str]) -> Option<String> {
    let l = xml.to_ascii_lowercase();
    let (start, tag) = tags.iter().filter_map(|t| l.find(&format!("<{t}")).map(|p| (p, *t))).min_by_key(|(p, _)| *p)?;
    let dicht = l[start..].find('>')? + start + 1;
    let eind = l[dicht..].find(&format!("</{tag}>"))? + dicht;
    let t = ontsnap(&xml[dicht..eind]);
    (!t.is_empty()).then_some(t)
}

fn eerste_titel(xml: &str) -> Option<String> {
    eerste_tag(xml, &["title"])
}

/// Waarde van een attribuut (bijv. `url` of `src`) na de eerste `attr="` in `s`; alleen http(s).
fn attr(s: &str, naam: &str) -> Option<String> {
    let l = s.to_ascii_lowercase();
    let key = format!("{naam}=\"");
    let start = l.find(&key)? + key.len();
    let eind = s[start..].find('"')? + start;
    let u = s[start..eind].trim().to_string();
    u.starts_with("http").then_some(u)
}

/// Eerste afbeelding-URL in een item: media:content/thumbnail of enclosure (url=), anders een <img src=>.
fn eerste_afbeelding(stuk: &str) -> Option<String> {
    let l = stuk.to_ascii_lowercase();
    for tag in ["media:content", "media:thumbnail", "enclosure"] {
        if let Some(p) = l.find(tag) {
            if let Some(u) = attr(&stuk[p..], "url") {
                return Some(u);
            }
        }
    }
    l.find("<img").and_then(|p| attr(&stuk[p..], "src"))
}

/// Verwijdert HTML-tags en comprimeert witruimte (feed-omschrijvingen bevatten vaak HTML).
fn strip_html(s: &str) -> String {
    let mut uit = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => uit.push(c),
            _ => {}
        }
    }
    uit.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Haalt de feed op en geeft tot 12 recente items terug.
pub async fn haal(url: &str) -> Vec<Item> {
    if !veilig(url) {
        return Vec::new();
    }
    let uit = tokio::process::Command::new("curl")
        .args(["-s", "-L", "-m", "12", "--max-filesize", "3000000", "-A", "p2000-web/feed", url])
        .output()
        .await;
    let Ok(uit) = uit else { return Vec::new() };
    let xml = String::from_utf8_lossy(&uit.stdout);
    let l = xml.to_ascii_lowercase();

    // Bron = feedtitel: eerste <title> vóór het eerste item/entry.
    let eerste_item = l.find("<item").or_else(|| l.find("<entry")).unwrap_or(xml.len());
    let bron = eerste_titel(&xml[..eerste_item]).unwrap_or_else(|| "feed".into());

    // Items: knip op <item> of <entry>.
    let sep = if l.contains("<item") { "<item" } else { "<entry" };
    let mut items = Vec::new();
    for stuk in xml.split(sep).skip(1) {
        if let Some(t) = eerste_titel(stuk) {
            let mut inhoud = eerste_tag(stuk, &["description", "summary", "content"]).map(|s| strip_html(&s)).unwrap_or_default();
            if inhoud.chars().count() > 400 {
                inhoud = inhoud.chars().take(400).collect::<String>() + "…";
            }
            let afbeelding = eerste_afbeelding(stuk).unwrap_or_default();
            items.push(Item { titel: t, bron: bron.clone(), inhoud, afbeelding });
            if items.len() >= 12 {
                break;
            }
        }
    }
    items
}

/// Haalt een afbeelding op (voor de proxy): bytes + media-type, alleen echte beeldformaten. `None` bij onveilig/fout.
pub async fn afbeelding(url: &str) -> Option<(Vec<u8>, &'static str)> {
    if !veilig(url) {
        return None;
    }
    let cache = IMG_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    // Cache-hit (vers)?
    if let Ok(c) = cache.lock() {
        if let Some((t, b, mt)) = c.get(url) {
            if t.elapsed() < IMG_TTL {
                return Some((b.clone(), mt));
            }
        }
    }
    let uit = tokio::process::Command::new("curl")
        .args(["-s", "-L", "-m", "15", "--max-filesize", "5000000", "-A", "p2000-web/img", url])
        .output()
        .await
        .ok()?;
    let b = uit.stdout;
    let mt = match b.as_slice() {
        [0xFF, 0xD8, 0xFF, ..] => "image/jpeg",
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        _ => return None,
    };
    // In de cache zetten; verlopen items opruimen en bij overvol legen.
    if let Ok(mut c) = cache.lock() {
        if c.len() >= IMG_MAX {
            c.retain(|_, (t, _, _)| t.elapsed() < IMG_TTL);
            if c.len() >= IMG_MAX {
                c.clear();
            }
        }
        c.insert(url.to_string(), (Instant::now(), b.clone(), mt));
    }
    Some((b, mt))
}
