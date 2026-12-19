//! Zoekexpressies voor `zoek=` (API, RSS) en het zoekveld van de app.
//!
//! - spatie of `&&` / `&` / `+` / `AND` / `EN`: allebei (EN)
//! - `||` / `|` / `OR` / `OF`: een van beide (OF); EN gaat vóór OF
//! - `!` / `NOT` / `NIET` ervoor: juist niet
//! - `( … )` groeperen, `"…"` letterlijke woordgroep
//!
//! Voorbeeld: `mmt uithoorn || amstelveen || traumaheli ouderkerk`
//! = (mmt EN uithoorn) OF amstelveen OF (traumaheli EN ouderkerk).
//!
//! Een term moet in de meldingtekst staan; hoofdletters maken niet uit. Eenheden (omschrijving, capcode)
//! tellen niet mee: daarvoor zijn de filters op capcode/discipline/regio.
//! De operatorwoorden tellen alleen in HOOFDLETTERS (`OF`), zodat je gewoon op "of" kunt zoeken.

use crate::api::Melding;

/// Grenzen voor publieke invoer (zoek= op API/RSS): langere tekst wordt afgekapt, diepere haakjes/`!` tellen
/// niet mee, meer termen worden genegeerd. Voorkomt stack overflow en enorme queries.
pub const MAX_TEKST: usize = 2_000;
pub const MAX_DIEPTE: usize = 16;
pub const MAX_TERMEN: usize = 32;

#[derive(Debug, Clone, PartialEq)]
pub enum Zoek {
    /// Zoekterm in kleine letters.
    Term(String),
    En(Vec<Zoek>),
    Of(Vec<Zoek>),
    Niet(Box<Zoek>),
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Woord(String),
    En,
    Of,
    Niet,
    Open,
    Dicht,
}

fn tokens(s: &str) -> Vec<Tok> {
    let mut uit = Vec::new();
    let mut c = s.chars().peekable();
    while let Some(&ch) = c.peek() {
        match ch {
            _ if ch.is_whitespace() => {
                c.next();
            }
            '(' => {
                c.next();
                uit.push(Tok::Open);
            }
            ')' => {
                c.next();
                uit.push(Tok::Dicht);
            }
            '|' => {
                c.next();
                c.next_if_eq(&'|');
                uit.push(Tok::Of);
            }
            '&' | '+' => {
                c.next();
                c.next_if_eq(&'&');
                uit.push(Tok::En);
            }
            '!' => {
                c.next();
                uit.push(Tok::Niet);
            }
            '"' => {
                c.next();
                let w: String = std::iter::from_fn(|| c.next_if(|x| *x != '"')).collect();
                c.next();
                if !w.trim().is_empty() {
                    uit.push(Tok::Woord(w.trim().to_lowercase()));
                }
            }
            _ => {
                let w: String =
                    std::iter::from_fn(|| c.next_if(|x| !x.is_whitespace() && !"()|&+\"".contains(*x))).collect();
                uit.push(match w.as_str() {
                    "AND" | "EN" => Tok::En,
                    "OR" | "OF" => Tok::Of,
                    "NOT" | "NIET" => Tok::Niet,
                    _ => Tok::Woord(w.to_lowercase()),
                });
            }
        }
    }
    uit
}

struct Parser {
    t: Vec<Tok>,
    i: usize,
    diepte: usize,
}

impl Parser {
    fn kijk(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }

    fn of(&mut self) -> Option<Zoek> {
        let mut delen = Vec::new();
        loop {
            delen.extend(self.en());
            match self.kijk() {
                Some(Tok::Of) => self.i += 1,
                _ => break,
            }
        }
        samen(delen, Zoek::Of)
    }

    fn en(&mut self) -> Option<Zoek> {
        let mut delen = Vec::new();
        loop {
            match self.kijk() {
                Some(Tok::En) => self.i += 1,
                Some(Tok::Woord(_) | Tok::Niet | Tok::Open) => delen.extend(self.los()),
                _ => break,
            }
        }
        samen(delen, Zoek::En)
    }

    fn los(&mut self) -> Option<Zoek> {
        let t = self.kijk()?.clone();
        self.i += 1;
        if matches!(t, Tok::Niet | Tok::Open) {
            if self.diepte >= MAX_DIEPTE {
                return None; // te diep: deze `(`/`!` telt niet mee
            }
            self.diepte += 1;
            let z = self.genest(t);
            self.diepte -= 1;
            return z;
        }
        match t {
            Tok::Woord(w) => Some(Zoek::Term(w)),
            _ => None,
        }
    }

    fn genest(&mut self, t: Tok) -> Option<Zoek> {
        match t {
            Tok::Woord(w) => Some(Zoek::Term(w)),
            Tok::Niet => {
                // `!!x` en `! ( )` netjes afhandelen; een losse `!` aan het eind telt niet
                matches!(self.kijk(), Some(Tok::Woord(_) | Tok::Niet | Tok::Open))
                    .then(|| self.los())
                    .flatten()
                    .map(|z| Zoek::Niet(Box::new(z)))
            }
            Tok::Open => {
                let z = self.of();
                if self.kijk() == Some(&Tok::Dicht) {
                    self.i += 1;
                }
                z
            }
            _ => None,
        }
    }
}

fn samen(mut delen: Vec<Zoek>, maak: fn(Vec<Zoek>) -> Zoek) -> Option<Zoek> {
    match delen.len() {
        0 => None,
        1 => delen.pop(),
        _ => Some(maak(delen)),
    }
}

impl Zoek {
    /// `None` bij een lege zoekopdracht (alles past).
    pub fn parse(s: &str) -> Option<Zoek> {
        let s: String = s.chars().take(MAX_TEKST).collect();
        let mut t = tokens(&s);
        // Na MAX_TERMEN woorden houdt het op
        if let Some((eind, _)) = t.iter().enumerate().filter(|(_, x)| matches!(x, Tok::Woord(_))).nth(MAX_TERMEN) {
            t.truncate(eind);
        }
        let mut p = Parser { t, i: 0, diepte: 0 };
        let mut delen = Vec::new();
        // Losse `)` of operators zonder iets ervoor overslaan in plaats van de rest te negeren
        while p.i < p.t.len() {
            match p.of() {
                Some(z) => delen.push(z),
                None => p.i += 1,
            }
        }
        samen(delen, Zoek::En)
    }

    /// Past bij `hooi` (zie [`hooi`], kleine letters).
    pub fn past(&self, hooi: &str) -> bool {
        match self {
            Zoek::Term(t) => hooi.contains(t.as_str()),
            Zoek::En(v) => v.iter().all(|z| z.past(hooi)),
            Zoek::Of(v) => v.iter().any(|z| z.past(hooi)),
            Zoek::Niet(z) => !z.past(hooi),
        }
    }

    pub fn past_melding(&self, m: &Melding) -> bool {
        self.past(&hooi(m))
    }

    /// SurrealQL-voorwaarde. `waarde` maakt van een zoekterm een uitdrukking: een parameter (`$z0`, server
    /// met bind) of een letterlijke string (frontend). Zelfde hooiberg als [`hooi`].
    pub fn sql(&self, waarde: &mut dyn FnMut(&str) -> String) -> String {
        match self {
            Zoek::Term(t) => format!("string::contains({HOOI_SQL}, {})", waarde(t)),
            Zoek::En(v) => format!("({})", v.iter().map(|z| z.sql(waarde)).collect::<Vec<_>>().join(" AND ")),
            Zoek::Of(v) => format!("({})", v.iter().map(|z| z.sql(waarde)).collect::<Vec<_>>().join(" OR ")),
            Zoek::Niet(z) => format!("!{}", z.sql(waarde)),
        }
    }
}

/// Alleen de meldingtekst, kleine letters.
pub const HOOI_SQL: &str = "string::lowercase(tekst)";

/// Waarin gezocht wordt (zie [`HOOI_SQL`]).
pub fn hooi(m: &Melding) -> String {
    m.tekst.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(s: &str) -> Zoek {
        Zoek::Term(s.into())
    }

    #[test]
    fn ontleden() {
        assert_eq!(Zoek::parse("   "), None);
        assert_eq!(Zoek::parse("Gebouwbrand"), Some(t("gebouwbrand")));
        assert_eq!(Zoek::parse("graag contact"), Some(Zoek::En(vec![t("graag"), t("contact")])));
        assert_eq!(Zoek::parse("\"graag contact\""), Some(t("graag contact")));
        let verwacht = Some(Zoek::Of(vec![
            Zoek::En(vec![t("mmt"), t("uithoorn")]),
            t("amstelveen"),
            Zoek::En(vec![t("traumaheli"), t("ouderkerk")]),
        ]));
        assert_eq!(Zoek::parse("mmt uithoorn || amstelveen || traumaheli ouderkerk"), verwacht);
        assert_eq!(Zoek::parse("mmt && uithoorn | amstelveen OR traumaheli+ouderkerk"), verwacht);
        assert_eq!(Zoek::parse("mmt EN uithoorn OF amstelveen OF traumaheli AND ouderkerk"), verwacht);
        assert_eq!(
            Zoek::parse("mmt (uithoorn | amstelveen) !test"),
            Some(Zoek::En(vec![
                t("mmt"),
                Zoek::Of(vec![t("uithoorn"), t("amstelveen")]),
                Zoek::Niet(Box::new(t("test")))
            ]))
        );
        // Kleine "of" is gewoon een zoekwoord; rommel breekt niets
        assert_eq!(Zoek::parse("of"), Some(t("of")));
        assert_eq!(Zoek::parse("|| a ) ( b !"), Some(Zoek::En(vec![t("a"), t("b")])));
    }

    #[test]
    fn passen() {
        let z = Zoek::parse("mmt (uithoorn || amstelveen) || traumaheli ouderkerk").unwrap();
        assert!(z.past("a1 (mmt) 13991 albert verweylaan 1422 uithoorn"));
        assert!(!z.past("a1 13174 wederik 1422 uithoorn"));
        assert!(z.past("a0 13991 traumaheli amstellandlaan ouderkerk aan de amstel"));
        assert!(!Zoek::parse("!brand").unwrap().past("p 1 gebouwbrand"));
        // Getallen zoeken in de tekst (ritnummer, postcode), niet op capcode
        assert!(Zoek::parse("13991").unwrap().past("a1 13991 uithoorn"));
    }

    #[test]
    fn diep_genest_crasht_niet() {
        // Publieke invoer (zoek= op /api/rss): geen stack overflow door haakjes of `!`, en begrensde omvang
        assert!(Zoek::parse(&"(".repeat(200_000)).is_none());
        let diep = "(".repeat(1_500) + "brand";
        let z = Zoek::parse(&diep).expect("brand blijft over");
        assert!(z.past("gebouwbrand"));
        assert!(Zoek::parse(&"!".repeat(200_000)).is_none());
        let veel = "a ".repeat(10_000);
        let mut n = 0;
        Zoek::parse(&veel).unwrap().sql(&mut |_| { n += 1; String::new() });
        assert!(n <= MAX_TERMEN, "{n}");
    }

    #[test]
    fn alleen_tekst_niet_eenheden() {
        let m: Melding = serde_json::from_value(serde_json::json!({
            "id": "x", "tijd": "2026-12-15T10:00:00Z", "tekst": "A1 13991 Amstellandlaan Ouderkerk",
            "capcodes": [1123114], "discipline": "ambulance", "prio": "high",
            "eenheden": [{ "capcode": 1123114, "omschrijving": "Traumaheli LifeLiner 1 - MMT" }]
        })).expect("melding");
        assert!(Zoek::parse("ouderkerk").unwrap().past_melding(&m));
        assert!(!Zoek::parse("traumaheli").unwrap().past_melding(&m));
        assert!(!Zoek::parse("1123114").unwrap().past_melding(&m));
    }

    #[test]
    fn surrealql() {
        let z = Zoek::parse("mmt uithoorn | 'x | 1123114").unwrap();
        let mut n = 0;
        let sql = z.sql(&mut |_| {
            n += 1;
            format!("$z{}", n - 1)
        });
        assert!(!HOOI_SQL.contains("eenheden"), "{HOOI_SQL}");
        assert_eq!(
            sql,
            format!(
                "((string::contains({HOOI_SQL}, $z0) AND string::contains({HOOI_SQL}, $z1)) OR string::contains({HOOI_SQL}, $z2) OR string::contains({HOOI_SQL}, $z3))"
            )
        );
    }
}
