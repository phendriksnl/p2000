//! Query builder: een query als data (`Vraag`) in plaats van vrije SurrealQL. De frontend bouwt hem met
//! klikken op, de server maakt er veilige SurrealQL van (alleen bekende velden en operatoren, waarden als
//! parameters). Dezelfde vraag werkt overal via `q=` (base64url-JSON, zie [`Vraag::naar_url`]):
//!
//! - `GET /api/builder?q=…[&formaat=csv]`: het resultaat (rijen, of groepen met tellingen)
//! - `GET /api/meldingen?q=…` en `GET /api/rss?q=…`: alleen het filter; geeft gewone meldingen
//!
//! Voorbeeld-JSON:
//! ```json
//! {"filter":{"of":true,"regels":[
//!     {"regels":[{"veld":"eenheden","op":"bevat","waarde":"mmt"},{"veld":"tekst","op":"bevat","waarde":"uithoorn"}]},
//!     {"veld":"gemeente","op":"is","waarde":"amstelveen"}]},
//!  "groepeer":["discipline"],"waarden":[{"functie":"aantal"}]}
//! ```

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::zoek::Zoek;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Soort {
    Tekst,
    Getal,
    Tijd,
    Bool,
    /// Lijst van getallen (capcodes).
    Lijst,
    /// Zoekexpressie (EN/OF/NIET) in tekst + eenheden, zie `zoek.rs`.
    Zoek,
}

pub struct Veld {
    pub naam: &'static str,
    pub label: &'static str,
    pub sql: &'static str,
    pub soort: Soort,
    /// Bekende waarden (keuzelijst in de builder).
    pub keuzes: &'static [&'static str],
}

const fn v(naam: &'static str, label: &'static str, sql: &'static str, soort: Soort) -> Veld {
    Veld { naam, label, sql, soort, keuzes: &[] }
}

/// Alle velden waarop gefilterd, gegroepeerd en gesorteerd kan worden.
pub const VELDEN: &[Veld] = &[
    v("zoek", "zoeken (tekst + eenheden)", "", Soort::Zoek),
    v("tijd", "tijd", "tijd", Soort::Tijd),
    v("datum", "datum (UTC)", "time::format(tijd, '%Y-%m-%d')", Soort::Tekst),
    v("uur", "uur (UTC)", "time::hour(tijd)", Soort::Getal),
    v("weekdag", "weekdag (1 = ma)", "time::wday(tijd)", Soort::Getal),
    v("tekst", "tekst", "tekst", Soort::Tekst),
    v("eenheden", "eenheden (omschrijving)", "<string> (eenheden.omschrijving ?? [])", Soort::Tekst),
    Veld {
        naam: "discipline",
        label: "discipline",
        sql: "discipline",
        soort: Soort::Tekst,
        keuzes: &["ambulance", "brandweer", "politie", "knrm", "onbekend"],
    },
    Veld { naam: "prio", label: "prio", sql: "prio", soort: Soort::Tekst, keuzes: &["high", "medium", "low", "unknown"] },
    v("regio", "veiligheidsregio (nr)", "regio", Soort::Getal),
    v("incident", "soort incident", "incident", Soort::Tekst),
    v("ziekenhuis", "ziekenhuis", "ziekenhuis", Soort::Tekst),
    v("woonplaats", "woonplaats", "locatie.woonplaats", Soort::Tekst),
    v("gemeente", "gemeente", "locatie.gemeente", Soort::Tekst),
    v("provincie", "provincie", "locatie.provincie", Soort::Tekst),
    Veld {
        naam: "precisie",
        label: "locatie-precisie",
        sql: "locatie.precisie",
        soort: Soort::Tekst,
        keuzes: &["hm", "adres", "woonplaats"],
    },
    v("capcodes", "capcodes", "capcodes", Soort::Lijst),
    v("aantal_capcodes", "aantal capcodes", "array::len(capcodes ?? [])", Soort::Getal),
    v("bundel", "incident-id (bundel)", "bundel", Soort::Tekst),
    v("bundel_n", "meldingen in incident", "bundel_n", Soort::Getal),
    v("test", "testoproep", "(test ?? false)", Soort::Bool),
    v("rssi", "RSSI (dBm)", "rssi", Soort::Getal),
    v("temp", "temperatuur (°C)", "weer.temp", Soort::Getal),
    v("wind", "wind (km/u)", "weer.wind_kmh", Soort::Getal),
    v("neerslag", "neerslag (mm)", "weer.neerslag_mm", Soort::Getal),
    v("id", "id", "record::id(id)", Soort::Tekst),
];

pub fn veld(naam: &str) -> Option<&'static Veld> {
    VELDEN.iter().find(|v| v.naam == naam)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Is,
    IsNiet,
    Bevat,
    BevatNiet,
    BegintMet,
    EindigtOp,
    Groter,
    GroterGelijk,
    Kleiner,
    KleinerGelijk,
    /// Een van (lijst).
    In,
    NietIn,
    Leeg,
    NietLeeg,
    /// Tijd: de laatste N uur.
    LaatsteUren,
    /// Zoekexpressie.
    Zoek,
}

impl Op {
    pub fn label(self, soort: Soort) -> &'static str {
        match (self, soort) {
            (Op::Groter, Soort::Tijd) => "na",
            (Op::GroterGelijk, Soort::Tijd) => "vanaf",
            (Op::Kleiner, Soort::Tijd) => "voor",
            (Op::KleinerGelijk, Soort::Tijd) => "t/m",
            (Op::In, Soort::Lijst) => "bevat een van",
            (Op::Is, _) => "is",
            (Op::IsNiet, _) => "is niet",
            (Op::Bevat, _) => "bevat",
            (Op::BevatNiet, _) => "bevat niet",
            (Op::BegintMet, _) => "begint met",
            (Op::EindigtOp, _) => "eindigt op",
            (Op::Groter, _) => ">",
            (Op::GroterGelijk, _) => "≥",
            (Op::Kleiner, _) => "<",
            (Op::KleinerGelijk, _) => "≤",
            (Op::In, _) => "is een van",
            (Op::NietIn, _) => "is geen van",
            (Op::Leeg, _) => "is leeg",
            (Op::NietLeeg, _) => "is niet leeg",
            (Op::LaatsteUren, _) => "laatste … uur",
            (Op::Zoek, _) => "zoekexpressie",
        }
    }

    /// Heeft deze operator een waarde nodig?
    pub fn met_waarde(self) -> bool {
        !matches!(self, Op::Leeg | Op::NietLeeg)
    }
}

/// Operatoren die bij een soort veld horen (de eerste is de standaard).
pub fn operatoren(soort: Soort) -> &'static [Op] {
    use Op::*;
    match soort {
        Soort::Tekst => &[Bevat, Is, IsNiet, BevatNiet, BegintMet, EindigtOp, In, NietIn, Leeg, NietLeeg],
        Soort::Getal => &[Is, IsNiet, Groter, GroterGelijk, Kleiner, KleinerGelijk, In, NietIn, Leeg, NietLeeg],
        Soort::Tijd => &[LaatsteUren, GroterGelijk, Groter, Kleiner, KleinerGelijk],
        Soort::Bool => &[Is],
        Soort::Lijst => &[Bevat, BevatNiet, In, Leeg, NietLeeg],
        Soort::Zoek => &[Zoek],
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Voorwaarde {
    pub veld: String,
    pub op: Op,
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub waarde: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Regel {
    Voorwaarde(Voorwaarde),
    Groep(Groep),
}

/// Regels die allemaal (EN) of één ervan (OF) moeten gelden; `niet` keert het om.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Groep {
    #[serde(default, skip_serializing_if = "is_false")]
    pub of: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub niet: bool,
    pub regels: Vec<Regel>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Functie {
    Aantal,
    Som,
    Gemiddelde,
    Min,
    Max,
}

impl Functie {
    pub const ALLE: [Functie; 5] = [Functie::Aantal, Functie::Som, Functie::Gemiddelde, Functie::Min, Functie::Max];

    pub fn label(self) -> &'static str {
        match self {
            Functie::Aantal => "aantal",
            Functie::Som => "som",
            Functie::Gemiddelde => "gemiddelde",
            Functie::Min => "minimum",
            Functie::Max => "maximum",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Aggregaat {
    pub functie: Functie,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub veld: Option<String>,
}

impl Aggregaat {
    /// Kolomnaam in het resultaat, bijv. `aantal`, `gemiddelde_rssi`.
    pub fn alias(&self) -> String {
        match (&self.functie, &self.veld) {
            (Functie::Aantal, _) | (_, None) => "aantal".into(),
            (f, Some(v)) => format!("{}_{v}", f.label()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sortering {
    /// Een veld, of de alias van een waarde (`aantal`, `gemiddelde_rssi`).
    pub veld: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub af: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vraag {
    #[serde(default)]
    pub filter: Groep,
    /// Kolommen zonder groeperen; leeg = tijd, discipline, prio, tekst.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kolommen: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groepeer: Vec<String>,
    /// Waarden per groep; bij groeperen zonder waarden: aantal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub waarden: Vec<Aggregaat>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sorteer: Vec<Sortering>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl Default for Vraag {
    fn default() -> Self {
        Vraag {
            filter: Groep {
                regels: vec![Regel::Voorwaarde(Voorwaarde { veld: "tijd".into(), op: Op::LaatsteUren, waarde: json!(24) })],
                ..Default::default()
            },
            kolommen: Vec::new(),
            groepeer: Vec::new(),
            waarden: Vec::new(),
            sorteer: Vec::new(),
            limit: None,
        }
    }
}

pub const STANDAARD_KOLOMMEN: [&str; 4] = ["tijd", "discipline", "prio", "tekst"];
pub const MAX_LIMIT: u32 = 1000;
const STANDAARD_LIMIT: u32 = 100;

/// Maakt van invoer in een tekstveld de waarde voor een voorwaarde (getal, lijst, kleine letters, …).
pub fn waarde_uit_tekst(soort: Soort, op: Op, tekst: &str) -> Value {
    let t = tekst.trim();
    let een = |s: &str| -> Value {
        match soort {
            Soort::Getal | Soort::Lijst | Soort::Tijd if op == Op::LaatsteUren || soort != Soort::Tijd => {
                s.replace(',', ".").parse::<f64>().ok().map(Value::from).unwrap_or(Value::Null)
            }
            Soort::Bool => Value::Bool(matches!(s.to_lowercase().as_str(), "ja" | "true" | "waar" | "1")),
            Soort::Tekst => Value::String(s.to_lowercase()),
            _ => Value::String(s.to_string()),
        }
    };
    if matches!(op, Op::In | Op::NietIn) {
        Value::Array(t.split(',').map(str::trim).filter(|s| !s.is_empty()).map(een).filter(|v| !v.is_null()).collect())
    } else if !op.met_waarde() {
        Value::Null
    } else {
        een(t)
    }
}

/// De waarde weer als tekst voor het invoerveld.
pub fn waarde_als_tekst(w: &Value) -> String {
    match w {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().map(waarde_als_tekst).collect::<Vec<_>>().join(", "),
        Value::Bool(true) => "ja".into(),
        Value::Bool(false) => "nee".into(),
        v => v.to_string(),
    }
}

/// Zet een waarde om naar een SurrealQL-uitdrukking (parameter of letterlijk).
pub type Param<'a> = &'a mut dyn FnMut(Value) -> String;

impl Voorwaarde {
    fn sql(&self, p: Param) -> Result<String, String> {
        let v = veld(&self.veld).ok_or_else(|| format!("onbekend veld '{}'", self.veld))?;
        if !operatoren(v.soort).contains(&self.op) {
            return Err(format!("'{}' kan niet bij veld '{}'", self.op.label(v.soort), v.naam));
        }
        let w = self.waarde.clone();
        let nodig = |ok: bool| if ok { Ok(()) } else { Err(format!("ongeldige waarde bij '{}'", v.naam)) };
        if self.op.met_waarde() {
            match (&w, self.op) {
                (Value::Array(a), Op::In | Op::NietIn) => nodig(!a.is_empty())?,
                (Value::Array(_), _) | (Value::Object(_), _) | (Value::Null, _) => nodig(false)?,
                _ => {}
            }
        }
        let x = v.sql;
        Ok(match v.soort {
            Soort::Zoek => match Zoek::parse(w.as_str().unwrap_or_default()) {
                Some(z) => z.sql(&mut |t| p(Value::String(t.into()))),
                None => "true".into(),
            },
            Soort::Tekst => {
                let laag = |w: Value| match w {
                    Value::String(s) => Value::String(s.to_lowercase()),
                    Value::Array(a) => Value::Array(a.into_iter().map(|x| json!(waarde_als_tekst(&x).to_lowercase())).collect()),
                    w => Value::String(waarde_als_tekst(&w).to_lowercase()),
                };
                let l = format!("string::lowercase(<string> ({x} ?? ''))");
                match self.op {
                    Op::Is => format!("{l} = {}", p(laag(w))),
                    Op::IsNiet => format!("{l} != {}", p(laag(w))),
                    Op::Bevat => format!("string::contains({l}, {})", p(laag(w))),
                    Op::BevatNiet => format!("!string::contains({l}, {})", p(laag(w))),
                    Op::BegintMet => format!("string::starts_with({l}, {})", p(laag(w))),
                    Op::EindigtOp => format!("string::ends_with({l}, {})", p(laag(w))),
                    Op::In => format!("{l} IN {}", p(laag(w))),
                    Op::NietIn => format!("{l} NOT IN {}", p(laag(w))),
                    Op::Leeg => format!("({x} ?? '') = ''"),
                    _ => format!("({x} ?? '') != ''"),
                }
            }
            Soort::Getal => {
                let getal = |w: &Value| w.is_number() || w.as_array().is_some_and(|a| a.iter().all(Value::is_number));
                if self.op.met_waarde() {
                    nodig(getal(&w))?;
                }
                match self.op {
                    Op::Is => format!("{x} = {}", p(w)),
                    Op::IsNiet => format!("{x} != {}", p(w)),
                    Op::Groter => format!("{x} > {}", p(w)),
                    Op::GroterGelijk => format!("{x} >= {}", p(w)),
                    Op::Kleiner => format!("{x} < {}", p(w)),
                    Op::KleinerGelijk => format!("{x} <= {}", p(w)),
                    Op::In => format!("{x} IN {}", p(w)),
                    Op::NietIn => format!("{x} NOT IN {}", p(w)),
                    Op::Leeg => format!("({x} = NONE OR {x} = NULL)"),
                    _ => format!("({x} != NONE AND {x} != NULL)"),
                }
            }
            Soort::Tijd => match self.op {
                Op::LaatsteUren => {
                    let uren = w.as_f64().filter(|u| *u > 0.0).ok_or("aantal uren moet een positief getal zijn")?;
                    format!("{x} >= time::now() - duration::from_mins({})", p(json!((uren * 60.0).round() as i64)))
                }
                op => {
                    let ruw = w.as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| format!("ongeldige waarde bij '{}'", v.naam))?;
                    let teken = match op {
                        Op::Groter => ">",
                        Op::GroterGelijk => ">=",
                        Op::Kleiner => "<",
                        _ => "<=",
                    };
                    // `d'...'`-literal in plaats van `<datetime>$b`: met een cast gebruikt SurrealDB 3 de index op
                    // `tijd` niet als bereik. Alleen strikt gevalideerde ISO-datums/tijden toestaan (injectieveilig).
                    match tijd_literal(ruw) {
                        Some(lit) => format!("{x} {teken} {lit}"),
                        None => format!("{x} {teken} <datetime>{}", p(w)),
                    }
                }
            },
            Soort::Bool => {
                let b = w.as_bool().or_else(|| w.as_str().map(|s| matches!(s, "ja" | "true"))).unwrap_or(true);
                format!("{x} = {}", p(json!(b)))
            }
            Soort::Lijst => {
                if self.op.met_waarde() {
                    nodig(w.is_number() || w.as_array().is_some_and(|a| a.iter().all(Value::is_number)))?;
                }
                match self.op {
                    Op::Bevat => format!("{x} CONTAINS {}", p(w)),
                    Op::BevatNiet => format!("{x} CONTAINSNOT {}", p(w)),
                    Op::In => format!("{x} CONTAINSANY {}", p(w)),
                    Op::Leeg => format!("array::len({x} ?? []) = 0"),
                    _ => format!("array::len({x} ?? []) > 0"),
                }
            }
        })
    }
}

impl Groep {
    pub fn sql(&self, p: Param) -> Result<String, String> {
        let delen: Vec<String> = self
            .regels
            .iter()
            .map(|r| match r {
                Regel::Voorwaarde(v) => v.sql(p),
                Regel::Groep(g) => g.sql(p),
            })
            .collect::<Result<_, _>>()?;
        let binnen = match delen.len() {
            0 => "true".to_string(),
            1 => delen.into_iter().next().unwrap(),
            _ => format!("({})", delen.join(if self.of { " OR " } else { " AND " })),
        };
        Ok(if self.niet { format!("!({binnen})") } else { binnen })
    }
}

fn groepeerbaar(naam: &str) -> Result<&'static Veld, String> {
    match veld(naam) {
        Some(v) if !matches!(v.soort, Soort::Zoek | Soort::Lijst) && naam != "tekst" => Ok(v),
        Some(_) => Err(format!("op '{naam}' kun je niet groeperen")),
        None => Err(format!("onbekend veld '{naam}'")),
    }
}

fn toonbaar(naam: &str) -> Result<&'static Veld, String> {
    match veld(naam) {
        Some(v) if v.soort != Soort::Zoek => Ok(v),
        _ => Err(format!("onbekende kolom '{naam}'")),
    }
}

impl Vraag {
    pub fn gegroepeerd(&self) -> bool {
        !self.groepeer.is_empty() || !self.waarden.is_empty()
    }

    /// Kolommen van het resultaat in de gekozen volgorde (SurrealDB geeft de sleutels alfabetisch terug).
    pub fn kolomnamen(&self) -> Vec<String> {
        let mut uit: Vec<String> = Vec::new();
        let mut erbij = |n: String| {
            if !uit.contains(&n) {
                uit.push(n);
            }
        };
        if self.gegroepeerd() {
            self.groepeer.iter().cloned().for_each(&mut erbij);
            if self.waarden.is_empty() {
                erbij("aantal".into());
            }
            self.waarden.iter().map(Aggregaat::alias).for_each(&mut erbij);
        } else {
            if self.kolommen.is_empty() {
                STANDAARD_KOLOMMEN.iter().map(|s| s.to_string()).for_each(&mut erbij);
            }
            self.kolommen.iter().cloned().for_each(&mut erbij);
            self.sorteer.iter().map(|s| s.veld.clone()).for_each(&mut erbij);
            if self.sorteer.is_empty() {
                erbij("tijd".into());
            }
        }
        uit
    }

    /// Alleen het filter, als WHERE-voorwaarde (voor `/api/meldingen` en `/api/rss`).
    pub fn waar(&self, p: Param) -> Result<String, String> {
        self.filter.sql(p)
    }

    /// De volledige SELECT.
    pub fn sql(&self, p: Param) -> Result<String, String> {
        let waar = self.filter.sql(p)?;
        let limit = self.limit.unwrap_or(STANDAARD_LIMIT).clamp(1, MAX_LIMIT);
        let mut velden: Vec<String> = Vec::new();
        let mut namen: Vec<String> = Vec::new();
        let sorteer: Vec<Sortering>;
        let groep;
        if self.gegroepeerd() {
            for g in &self.groepeer {
                let v = groepeerbaar(g)?;
                if !namen.iter().any(|n| n == v.naam) {
                    velden.push(format!("{} AS {}", v.sql, v.naam));
                    namen.push(v.naam.into());
                }
            }
            let waarden = if self.waarden.is_empty() { vec![Aggregaat { functie: Functie::Aantal, veld: None }] } else { self.waarden.clone() };
            for a in &waarden {
                let expr = match (a.functie, &a.veld) {
                    (Functie::Aantal, _) => "count()".to_string(),
                    (f, Some(n)) => {
                        let v = veld(n).ok_or_else(|| format!("onbekend veld '{n}'"))?;
                        match (f, v.soort) {
                            (Functie::Min, Soort::Tijd) => format!("time::min({})", v.sql),
                            (Functie::Max, Soort::Tijd) => format!("time::max({})", v.sql),
                            (_, Soort::Getal) => {
                                let m = match f {
                                    Functie::Som => "sum",
                                    Functie::Gemiddelde => "mean",
                                    Functie::Min => "min",
                                    _ => "max",
                                };
                                format!("math::{m}({})", v.sql)
                            }
                            _ => return Err(format!("{} van '{n}' kan niet (geen getal)", f.label())),
                        }
                    }
                    (f, None) => return Err(format!("{} heeft een veld nodig", f.label())),
                };
                let alias = a.alias();
                if !namen.contains(&alias) {
                    velden.push(format!("{expr} AS {alias}"));
                    namen.push(alias);
                }
            }
            for s in &self.sorteer {
                if !namen.contains(&s.veld) {
                    return Err(format!("sorteren op '{}' kan alleen als je erop groepeert of het als waarde hebt", s.veld));
                }
            }
            sorteer = if self.sorteer.is_empty() {
                vec![Sortering { veld: waarden[0].alias(), af: true }]
            } else {
                self.sorteer.clone()
            };
            groep = if self.groepeer.is_empty() { " GROUP ALL".to_string() } else { format!(" GROUP BY {}", self.groepeer.join(", ")) };
        } else {
            let kolommen: Vec<String> =
                if self.kolommen.is_empty() { STANDAARD_KOLOMMEN.iter().map(|s| s.to_string()).collect() } else { self.kolommen.clone() };
            sorteer = if self.sorteer.is_empty() { vec![Sortering { veld: "tijd".into(), af: true }] } else { self.sorteer.clone() };
            for k in kolommen.iter().chain(sorteer.iter().map(|s| &s.veld)) {
                let v = toonbaar(k)?;
                if !namen.iter().any(|n| n == v.naam) {
                    velden.push(if v.sql == v.naam { v.naam.to_string() } else { format!("{} AS {}", v.sql, v.naam) });
                    namen.push(v.naam.into());
                }
            }
            groep = String::new();
        }
        let orde: Vec<String> = sorteer.iter().map(|s| format!("{} {}", s.veld, if s.af { "DESC" } else { "ASC" })).collect();
        Ok(format!("SELECT {} FROM melding WHERE {waar}{groep} ORDER BY {} LIMIT {limit}", velden.join(", "), orde.join(", ")))
    }

    /// Voor `q=` in een URL: base64url (zonder opvulling) van de compacte JSON.
    pub fn naar_url(&self) -> String {
        base64url(serde_json::to_string(self).unwrap_or_default().as_bytes())
    }

    /// Leest `q=`: base64url-JSON, of gewone JSON (begint met `{`). Publieke invoer: begrensd in lengte,
    /// nestdiepte en aantal regels.
    pub fn van_url(q: &str) -> Result<Vraag, String> {
        let q = q.trim();
        if q.len() > MAX_URL {
            return Err(format!("q= is te lang (max {MAX_URL} tekens)"));
        }
        let json = if q.starts_with('{') {
            q.to_string()
        } else {
            String::from_utf8(van_base64url(q).ok_or("q= is geen geldige base64url")?).map_err(|_| "q= is geen UTF-8".to_string())?
        };
        let v: Vraag = serde_json::from_str(&json).map_err(|e| format!("q= is geen geldige vraag: {e}"))?;
        let mut regels = 0;
        omvang(&v.filter, 1, &mut regels)?;
        Ok(v)
    }
}

pub const MAX_URL: usize = 8_192;
pub const MAX_DIEPTE: usize = 8;
pub const MAX_REGELS: usize = 64;

fn omvang(g: &Groep, diepte: usize, regels: &mut usize) -> Result<(), String> {
    if diepte > MAX_DIEPTE {
        return Err(format!("q= is te diep genest (max {MAX_DIEPTE} groepen)"));
    }
    for r in &g.regels {
        *regels += 1;
        if *regels > MAX_REGELS {
            return Err(format!("q= heeft te veel regels (max {MAX_REGELS})"));
        }
        if let Regel::Groep(sub) = r {
            omvang(sub, diepte + 1, regels)?;
        }
    }
    Ok(())
}

/// SurrealQL-literal voor een JSON-waarde (voorvertoning in de builder; de server gebruikt parameters).
pub fn letterlijk(w: &Value) -> String {
    serde_json::to_string(w).unwrap_or_else(|_| "NONE".into())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64url(data: &[u8]) -> String {
    let mut uit = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..=c.len() {
            uit.push(B64[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    uit
}

fn van_base64url(s: &str) -> Option<Vec<u8>> {
    let mut bits = 0u32;
    let mut n = 0;
    let mut uit = Vec::new();
    for ch in s.trim_end_matches('=').bytes() {
        // Ook gewone base64 accepteren (+ / i.p.v. - _)
        let ch = match ch {
            b'+' | b' ' => b'-',
            b'/' => b'_',
            c => c,
        };
        let w = B64.iter().position(|&b| b == ch)? as u32;
        bits = bits << 6 | w;
        n += 6;
        if n >= 8 {
            n -= 8;
            uit.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    Some(uit)
}

/// Zet een strikt gevalideerde datum (`YYYY-MM-DD`) of RFC 3339-tijdstip om naar een SurrealQL `d'...'`-literal,
/// zodat SurrealDB 3 de index op `tijd` gebruikt in plaats van een volledige scan door `<datetime>$param`.
fn tijd_literal(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let cijfer = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let datum_ok = b.len() >= 10
        && cijfer(0) && cijfer(1) && cijfer(2) && cijfer(3)
        && b[4] == b'-' && cijfer(5) && cijfer(6)
        && b[7] == b'-' && cijfer(8) && cijfer(9);
    if !datum_ok {
        return None;
    }
    if b.len() == 10 {
        return Some(format!("d'{s}T00:00:00Z'"));
    }
    let tijd_ok = b.len() >= 17
        && (b[10] == b'T' || b[10] == b' ')
        && b[11..].iter().all(|c| c.is_ascii_digit() || matches!(*c, b':' | b'.' | b'+' | b'-' | b'Z'))
        && (s.ends_with('Z') || b.len() >= 22);
    tijd_ok.then(|| format!("d'{}'", s.replacen(' ', "T", 1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(v: &Vraag) -> (String, Vec<Value>) {
        let mut p = Vec::new();
        let sql = v
            .sql(&mut |w| {
                p.push(w);
                format!("$b{}", p.len() - 1)
            })
            .unwrap();
        (sql, p)
    }

    #[test]
    fn base64_heen_en_terug() {
        for s in ["", "a", "ab", "abc", "abcd", "{\"filter\":{\"regels\":[]}} é ✓"] {
            assert_eq!(van_base64url(&base64url(s.as_bytes())).unwrap(), s.as_bytes());
        }
        let v = Vraag::default();
        assert_eq!(Vraag::van_url(&v.naar_url()).unwrap(), v);
        assert_eq!(Vraag::van_url("{\"groepeer\":[\"prio\"]}").unwrap().groepeer, vec!["prio".to_string()]);
    }

    #[test]
    fn lijst_met_filter() {
        let v: Vraag = serde_json::from_value(json!({"filter":{"of":true,"regels":[
            {"regels":[{"veld":"eenheden","op":"bevat","waarde":"MMT"},{"veld":"tekst","op":"bevat","waarde":"uithoorn"}]},
            {"veld":"gemeente","op":"is","waarde":"Amstelveen"},
            {"niet":true,"regels":[{"veld":"prio","op":"in","waarde":["low"]}]}]},
            "kolommen":["tijd","tekst"],"sorteer":[{"veld":"rssi"}]}))
        .unwrap();
        let (sql, p) = params(&v);
        assert_eq!(
            sql,
            "SELECT tijd, tekst, rssi FROM melding WHERE ((string::contains(string::lowercase(<string> (<string> (eenheden.omschrijving ?? []) ?? '')), $b0) AND string::contains(string::lowercase(<string> (tekst ?? '')), $b1)) OR string::lowercase(<string> (locatie.gemeente ?? '')) = $b2 OR !(string::lowercase(<string> (prio ?? '')) IN $b3)) ORDER BY rssi ASC LIMIT 100"
        );
        assert_eq!(p, vec![json!("mmt"), json!("uithoorn"), json!("amstelveen"), json!(["low"])]);
    }

    #[test]
    fn groeperen() {
        let v: Vraag = serde_json::from_value(json!({"filter":{"regels":[{"veld":"tijd","op":"laatste_uren","waarde":24}]},
            "groepeer":["discipline","uur"],"waarden":[{"functie":"aantal"},{"functie":"gemiddelde","veld":"rssi"}]}))
        .unwrap();
        let (sql, p) = params(&v);
        assert_eq!(sql, "SELECT discipline AS discipline, time::hour(tijd) AS uur, count() AS aantal, math::mean(rssi) AS gemiddelde_rssi FROM melding WHERE tijd >= time::now() - duration::from_mins($b0) GROUP BY discipline, uur ORDER BY aantal DESC LIMIT 100");
        assert_eq!(p, vec![json!(1440)]);
    }

    #[test]
    fn fouten() {
        let fout = |j: Value| serde_json::from_value::<Vraag>(j).unwrap().sql(&mut |_| "$x".into()).unwrap_err();
        fout(json!({"filter":{"regels":[{"veld":"bestaatniet","op":"is","waarde":1}]}}));
        fout(json!({"filter":{"regels":[{"veld":"regio","op":"is","waarde":"13; DELETE melding"}]}}));
        fout(json!({"filter":{"regels":[{"veld":"tijd","op":"bevat","waarde":"x"}]}}));
        fout(json!({"kolommen":["tekst; DELETE melding"]}));
        fout(json!({"groepeer":["tekst"]}));
        fout(json!({"groepeer":["prio"],"sorteer":[{"veld":"tijd"}]}));
        fout(json!({"waarden":[{"functie":"som","veld":"tekst"}]}));
    }

    #[test]
    fn waarden_uit_tekst() {
        assert_eq!(waarde_uit_tekst(Soort::Getal, Op::In, "13, 14,x"), json!([13.0, 14.0]));
        assert_eq!(waarde_uit_tekst(Soort::Tekst, Op::Is, " Amstelveen "), json!("amstelveen"));
        assert_eq!(waarde_uit_tekst(Soort::Tijd, Op::LaatsteUren, "1,5"), json!(1.5));
        assert_eq!(waarde_uit_tekst(Soort::Tijd, Op::GroterGelijk, "2026-11-19"), json!("2026-11-19"));
    }

    #[test]
    fn tijd_gebruikt_literal() {
        let v: Vraag = serde_json::from_value(json!({"filter":{"regels":[
            {"veld":"tijd","op":"groter_gelijk","waarde":"2026-11-19"},
            {"veld":"tijd","op":"kleiner","waarde":"2026-11-20T12:30:00Z"}
        ]}}))
        .unwrap();
        let (sql, p) = params(&v);
        assert!(sql.contains("tijd >= d'2026-11-19T00:00:00Z'"), "{sql}");
        assert!(sql.contains("tijd < d'2026-11-20T12:30:00Z'"), "{sql}");
        assert!(p.is_empty(), "{p:?}");
        // Injectiepoging valt terug op parameterbinding
        assert_eq!(tijd_literal("2026-11-19'; DELETE melding"), None);
    }

    #[test]
    fn te_grote_vraag_geweigerd() {
        let mut g = serde_json::json!({ "regels": [{ "veld": "tekst", "op": "bevat", "waarde": "x" }] });
        for _ in 0..(MAX_DIEPTE + 1) {
            g = serde_json::json!({ "regels": [g] });
        }
        let diep = serde_json::json!({ "filter": g }).to_string();
        assert!(Vraag::van_url(&diep).unwrap_err().contains("te diep"));
        let regels: Vec<_> = (0..MAX_REGELS + 1).map(|_| serde_json::json!({ "veld": "tekst", "op": "bevat", "waarde": "x" })).collect();
        let breed = serde_json::json!({ "filter": { "regels": regels } }).to_string();
        assert!(Vraag::van_url(&breed).unwrap_err().contains("te veel"));
        assert!(Vraag::van_url(&"A".repeat(MAX_URL + 1)).unwrap_err().contains("te lang"));
    }
}
