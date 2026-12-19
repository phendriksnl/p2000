//! Parsen van de regels die de P2000 T-Echo decoder over de seriële lijn stuurt.
//!
//! Twee soorten regels:
//! - JSON (één bericht per regel), bijv.
//!   `{"v":1,"ts":"...Z","uptime_ms":..,"capcodes":[..],"type":"alpha","msg":"..","frag":"K","cycle":12,"frame":56,"rssi":-103.5,"gps":null}`
//! - debug, beginnend met `#`, o.a.
//!   `# alive 1170s: syncs 138 frames 136 pages 66 | gps nofix 0 sats | 2026-..Z | ble advertising | vbat 3.89`
//!   `# sync #139 pol - rssi -105.5: frame 12.054 fixed 0 bits, 0 bad words, 0 pages`

use serde::{Deserialize, Serialize};

pub use p2000_model::{classify, Page, Prio};

/// Periodieke statusregel (`# alive ...`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Alive {
    pub uptime_s: Option<u64>,
    pub syncs: Option<u64>,
    pub frames: Option<u64>,
    pub pages: Option<u64>,
    pub gps: Option<String>,
    pub time: Option<String>,
    pub ble: Option<String>,
    pub vbat: Option<f32>,
}

/// Synchronisatie-/framedebug (`# sync ...`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Sync {
    pub n: Option<u64>,
    pub rssi: Option<f32>,
    pub fixed_bits: Option<u32>,
    pub bad_words: Option<u32>,
    pub pages: Option<u32>,
}

#[derive(Debug, Clone)]
pub enum Line {
    Page(Page),
    Alive(Alive),
    Sync(Sync),
    /// Overige `#`-regel (zonder het `#`-prefix).
    Debug(String),
    /// JSON die niet als bericht te parsen was, of onbekende regel.
    Unknown(String),
}

pub fn parse_line(line: &str) -> Line {
    let line = line.trim();
    if let Some(rest) = line.strip_prefix('#') {
        let rest = rest.trim();
        if let Some(a) = rest.strip_prefix("alive ") {
            return Line::Alive(parse_alive(a));
        }
        if let Some(s) = rest.strip_prefix("sync ") {
            return Line::Sync(parse_sync(s));
        }
        return Line::Debug(rest.to_string());
    }
    if line.starts_with('{') {
        if let Ok(p) = serde_json::from_str::<Page>(line) {
            return Line::Page(p);
        }
        // Beschadigde berichten (`"damaged":true`) kunnen ruwe stuurtekens of een
        // onge-escapete `"`/`\` in `msg` bevatten; probeer de regel te repareren.
        if let Some(p) = repair_msg(line).and_then(|l| serde_json::from_str::<Page>(&l).ok()) {
            return Line::Page(p);
        }
    }
    Line::Unknown(line.to_string())
}

/// Zet de inhoud van het `msg`-veld opnieuw correct ge-escaped neer, met stuurtekens als `?`.
/// Gaat uit van de veldvolgorde van de firmware: `msg` wordt gevolgd door `frag`/`damaged`/`cycle`.
fn repair_msg(line: &str) -> Option<String> {
    const START: &str = r#""msg":""#;
    let s = line.find(START)? + START.len();
    let e = [r#"","frag":"#, r#"","damaged":"#, r#"","cycle":"#]
        .iter()
        .filter_map(|k| line[s..].rfind(k))
        .min()?
        + s;
    let msg: String = line[s..e].chars().map(|c| if c.is_control() { '?' } else { c }).collect();
    let quoted = serde_json::to_string(&msg).ok()?;
    let rest: String = line[e + 1..].chars().map(|c| if c.is_control() { '?' } else { c }).collect();
    Some(format!("{}{}{}", &line[..s - 1], quoted, rest))
}

/// Getal direct na `key` in een witruimte-gescheiden reeks tokens.
fn after<T: std::str::FromStr>(tokens: &[&str], key: &str) -> Option<T> {
    let i = tokens.iter().position(|t| *t == key)?;
    tokens
        .get(i + 1)?
        .trim_matches(|c: char| c == ',' || c == ':' || c == '#' || c == 's')
        .parse()
        .ok()
}

fn parse_alive(s: &str) -> Alive {
    // "1170s: syncs 138 frames 136 pages 66 | gps nofix 0 sats | 2026-..Z | ble advertising | vbat 3.89"
    let parts: Vec<&str> = s.split('|').map(str::trim).collect();
    let mut a = Alive::default();
    if let Some(first) = parts.first() {
        let t: Vec<&str> = first.split_whitespace().collect();
        a.uptime_s = t.first().and_then(|u| u.trim_end_matches(':').trim_end_matches('s').parse().ok());
        a.syncs = after(&t, "syncs");
        a.frames = after(&t, "frames");
        a.pages = after(&t, "pages");
    }
    for p in parts.iter().skip(1) {
        if let Some(g) = p.strip_prefix("gps ") {
            a.gps = Some(g.to_string());
        } else if let Some(b) = p.strip_prefix("ble ") {
            a.ble = Some(b.to_string());
        } else if let Some(v) = p.strip_prefix("vbat ") {
            a.vbat = v.trim().parse().ok();
        } else if p.len() >= 19 && p.as_bytes()[4] == b'-' {
            a.time = Some(p.to_string());
        }
    }
    a
}

fn parse_sync(s: &str) -> Sync {
    // "#139 pol - rssi -105.5: frame 12.054 fixed 0 bits, 0 bad words, 0 pages"
    let t: Vec<&str> = s.split_whitespace().collect();
    let num_before = |key: &str| -> Option<u32> {
        let i = t.iter().position(|x| x.trim_end_matches(',') == key)?;
        t.get(i.checked_sub(1)?)?.parse().ok()
    };
    Sync {
        n: t.first().and_then(|n| n.trim_start_matches('#').parse().ok()),
        rssi: t
            .iter()
            .position(|x| *x == "rssi")
            .and_then(|i| t.get(i + 1))
            .and_then(|r| r.trim_end_matches(':').parse().ok()),
        fixed_bits: t
            .iter()
            .position(|x| *x == "fixed")
            .and_then(|i| t.get(i + 1))
            .and_then(|r| r.parse().ok()),
        bad_words: t
            .windows(2)
            .position(|w| w[0] == "bad" && w[1].starts_with("words"))
            .and_then(|i| t.get(i.checked_sub(1)?))
            .and_then(|r| r.parse().ok()),
        pages: num_before("pages"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn page() {
        let l = r#"{"v":1,"ts":"2026-10-28T09:49:28Z","uptime_ms":1174220,"capcodes":[1420217,1420999],"type":"alpha","msg":"afd Chir.","frag":"K","cycle":12,"frame":56,"rssi":-103.5,"gps":null,"new":7}"#;
        match parse_line(l) {
            Line::Page(p) => {
                assert_eq!(p.capcodes, vec![1420217, 1420999]);
                assert_eq!(p.msg, "afd Chir.");
                assert_eq!(p.rssi, Some(-103.5));
                assert_eq!(p.extra.get("new"), Some(&Value::from(7)));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn damaged_page() {
        for (line, want) in [
            ("{\"v\":1,\"capcodes\":[1520039],\"type\":\"alpha\",\"msg\":\"A1 Hoef\u{1}\u{1b}kade\",\"frag\":\"K\",\"damaged\":true,\"cycle\":4}", "A1 Hoef??kade"),
            (r#"{"v":1,"capcodes":[1],"type":"alpha","msg":"A1 "x\y","damaged":true,"cycle":4}"#, r#"A1 "x\y"#),
        ] {
            match parse_line(line) {
                Line::Page(p) => {
                    assert_eq!(p.msg, want);
                    assert_eq!(p.extra.get("damaged"), Some(&Value::from(true)));
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn alive() {
        let l = "# alive 1170s: syncs 138 frames 136 pages 66 | gps nofix 0 sats | 2026-10-28T09:49:24Z | ble advertising | vbat 3.89";
        match parse_line(l) {
            Line::Alive(a) => assert_eq!(
                a,
                Alive {
                    uptime_s: Some(1170),
                    syncs: Some(138),
                    frames: Some(136),
                    pages: Some(66),
                    gps: Some("nofix 0 sats".into()),
                    time: Some("2026-10-28T09:49:24Z".into()),
                    ble: Some("advertising".into()),
                    vbat: Some(3.89),
                }
            ),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn sync() {
        let l = "# sync #140 pol - rssi -104.5: frame 12.055 fixed 17 bits, 3 bad words, 0 pages";
        match parse_line(l) {
            Line::Sync(s) => assert_eq!(
                s,
                Sync { n: Some(140), rssi: Some(-104.5), fixed_bits: Some(17), bad_words: Some(3), pages: Some(0) }
            ),
            other => panic!("{other:?}"),
        }
    }


    #[test]
    fn sample_log() {
        let log = include_str!("../docs/sample_uart.log");
        let pages = log.lines().filter(|l| matches!(parse_line(l), Line::Page(_))).count();
        let unknown = log.lines().filter(|l| !l.trim().is_empty()).filter(|l| matches!(parse_line(l), Line::Unknown(_))).count();
        assert_eq!(pages, 5);
        assert_eq!(unknown, 0);
    }
}
