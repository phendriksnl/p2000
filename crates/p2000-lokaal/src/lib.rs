use anyhow::{ensure, Result};
use chrono::{DateTime, Utc, Datelike, Timelike};
use p2000_model::{api::*, incident, regio, zoek::Zoek, Message};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};

pub mod radio;

#[derive(Default, Deserialize)]
pub struct Filter {
    pub limit: Option<u32>,
    pub voor: Option<String>,
    pub na: Option<String>,
    pub zoek: Option<String>,
    pub discipline: Option<String>,
    pub prio: Option<String>,
    pub capcode: Option<u32>,
    pub regio: Option<String>,
    pub test: Option<bool>,
    pub incident: Option<String>,
    pub q: Option<String>,
    #[serde(skip)] pub offset: u64,
    #[serde(skip)] pub tot_id: Option<i64>,
}

pub trait Opslag: Send {
    fn ingest(&mut self, bericht: Message) -> Result<LiveEvent>;
    fn meldingen(&self, filter: Filter) -> Result<Vec<Melding>>;
    fn detail(&self, id: &str, bundel: bool) -> Result<Vec<Melding>>;
    fn stats(&self, uren: u32) -> Result<Stats>;
    fn opruimen(&self, dagen: u32) -> Result<()>;
}

pub struct Sqlite(Connection);

impl Sqlite {
    pub fn lezer(pad: &str) -> Result<Self> {
        Ok(Self(Connection::open_with_flags(pad, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?))
    }

    pub fn laatste_id(&self) -> Result<i64> {
        Ok(self.0.query_row("SELECT coalesce(max(id),0) FROM melding", [], |r| r.get(0))?)
    }

    pub fn open(pad: &str) -> Result<Self> {
        let db = Connection::open(pad)?;
        db.execute_batch("
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            CREATE TABLE IF NOT EXISTS melding(
                id INTEGER PRIMARY KEY AUTOINCREMENT, tijd INTEGER NOT NULL,
                tekst TEXT NOT NULL, bundel INTEGER, data TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS op_tijd ON melding(tijd);
            CREATE INDEX IF NOT EXISTS op_bundel ON melding(bundel);
            CREATE VIRTUAL TABLE IF NOT EXISTS zoek USING fts5(tekst, tokenize='trigram');
            CREATE TRIGGER IF NOT EXISTS zoek_in AFTER INSERT ON melding BEGIN
                INSERT INTO zoek(rowid,tekst) VALUES(new.id,new.tekst);
            END;
            CREATE TRIGGER IF NOT EXISTS zoek_uit AFTER DELETE ON melding BEGIN
                DELETE FROM zoek WHERE rowid=old.id;
            END;")?;
        Ok(Self(db))
    }
}

// Elke term wordt afzonderlijk gebonden. Korte termen passen niet in de trigramindex.
fn voorwaarde(z: &Zoek, waarden: &mut Vec<String>) -> String {
    match z {
        Zoek::Term(t) if t.chars().count() >= 3 => {
            waarden.push(format!("\"{}\"", t.replace('"', "\"\"")));
            "id IN (SELECT rowid FROM zoek WHERE zoek MATCH ?)".into()
        }
        Zoek::Term(t) => {
            waarden.push(t.clone());
            "instr(tekst,?)>0".into()
        }
        Zoek::Niet(t) => format!("NOT ({})", voorwaarde(t, waarden)),
        Zoek::En(v) | Zoek::Of(v) => {
            let op = if matches!(z, Zoek::En(_)) { " AND " } else { " OR " };
            format!("({})", v.iter().map(|t| voorwaarde(t, waarden)).collect::<Vec<_>>().join(op))
        }
    }
}

impl Opslag for Sqlite {
    fn ingest(&mut self, b: Message) -> Result<LiveEvent> {
        let t = DateTime::parse_from_rfc3339(&b.received_at)?.with_timezone(&Utc);
        let tijd = t.timestamp_millis();
        let tekst = b.page.msg.trim();
        ensure!(!tekst.is_empty(), "lege melding");
        let sleutel = tekst.to_lowercase();
        let tx = self.0.transaction()?;
        let oud: Option<String> = tx.query_row(
            "SELECT data FROM melding WHERE tijd BETWEEN ? AND ? AND tekst=? ORDER BY tijd DESC LIMIT 1",
            params![tijd-180_000, tijd+180_000, sleutel], |r| r.get(0)).optional()?;
        let (actie, mut m) = if let Some(data) = oud {
            (Actie::Bijgewerkt, serde_json::from_str::<Melding>(&data)?)
        } else {
            let (postcode, plaats) = postcode_plaats(tekst).unzip();
            // Alleen een volledige postcode gebruiken voor lokale bundeling.
            let groep: Option<i64> = if let Some(pc) = &postcode {
                tx.query_row("SELECT bundel FROM melding WHERE tijd BETWEEN ? AND ?
                    AND json_extract(data,'$.postcode')=? ORDER BY tijd DESC LIMIT 1",
                    params![tijd-900_000, tijd, pc], |r| r.get(0)).optional()?
            } else { None };
            tx.execute("INSERT INTO melding(tijd,tekst,data) VALUES(?,?,'{}')", params![tijd,sleutel])?;
            let id = tx.last_insert_rowid();
            (Actie::Nieuw, Melding {
                id: id.to_string(), tijd: t.to_rfc3339(), tekst: tekst.into(),
                discipline: b.discipline, prio: b.prio, soort: b.page.kind,
                beschadigd: b.page.extra.get("damaged").and_then(|v| v.as_bool()).unwrap_or(false),
                postcode, plaats: plaats.flatten().or_else(|| regio::plaatsnaam(tekst)),
                regio: regio::regio(tekst), test: p2000_model::is_test(tekst),
                incident: incident::soort(tekst).map(str::to_owned),
                ziekenhuis: incident::ziekenhuis(tekst).map(str::to_owned),
                bundel: Some(groep.unwrap_or(id).to_string()), bundel_n: Some(1),
                eenheden: vec![], locatie: None, weer: None, nodes: vec![], capcodes: vec![], rssi: None,
            })
        };
        if !m.nodes.contains(&b.node) { m.nodes.push(b.node); }
        m.capcodes.extend(b.page.capcodes);
        m.capcodes.sort_unstable();
        m.capcodes.dedup();
        m.rssi = m.rssi.into_iter().chain(b.page.rssi).reduce(f32::max);
        tx.execute("UPDATE melding SET data=?, bundel=? WHERE id=?", params![serde_json::to_string(&m)?,m.bundel,m.id])?;
        if actie == Actie::Nieuw {
            let n = tx.query_row("SELECT count(*) FROM melding WHERE bundel=?", [&m.bundel], |r| r.get::<_,u32>(0))?;
            if n > 1 {
                m.bundel_n = Some(n);
                tx.execute("UPDATE melding SET data=json_set(data,'$.bundel_n',?) WHERE bundel=?", params![n,m.bundel])?;
            }
        }
        tx.commit()?;
        Ok(LiveEvent::Melding { actie, melding: m })
    }

    fn meldingen(&self, f: Filter) -> Result<Vec<Melding>> {
        ensure!(f.q.as_deref().unwrap_or("").is_empty(), "Builder-filter niet beschikbaar");
        let mut sql = "SELECT data FROM melding WHERE 1".to_string();
        let mut args = Vec::new();
        for (tijd, op) in [(f.na, ">="), (f.voor, "<")] {
            if let Some(t) = tijd {
                sql.push_str(&format!(" AND tijd {op} ?"));
                args.push(DateTime::parse_from_rfc3339(&t)?.timestamp_millis().to_string());
            }
        }
        if let Some(s) = f.zoek {
            ensure!(s.len() <= 256 && !s.contains('\0'), "ongeldige zoekvraag");
            if let Some(z) = Zoek::parse(&s) {
                sql.push_str(" AND ");
                sql.push_str(&voorwaarde(&z, &mut args));
            }
        }
        for (veld, lijst) in [("discipline",f.discipline), ("prio",f.prio), ("regio",f.regio), ("incident",f.incident)] {
            if let Some(l) = lijst.filter(|l| !l.is_empty()) {
                let waarden: Vec<_> = l.split(',').map(|s| s.trim().to_owned()).collect();
                let plekken = vec!["?"; waarden.len()].join(",");
                sql.push_str(&format!(" AND CAST(json_extract(data,'$.{veld}') AS TEXT) IN ({plekken})"));
                args.extend(waarden);
            }
        }
        if f.test == Some(false) { sql.push_str(" AND NOT json_extract(data,'$.test')"); }
        if let Some(c) = f.capcode {
            sql.push_str(" AND EXISTS (SELECT 1 FROM json_each(data,'$.capcodes') WHERE value=CAST(? AS INTEGER))");
            args.push(c.to_string());
        }
        if let Some(id) = f.tot_id {
            sql.push_str(" AND id<=?");
            args.push(id.to_string());
        }
        sql.push_str(" ORDER BY tijd DESC,id DESC LIMIT ? OFFSET ?");
        args.push(f.limit.unwrap_or(200).clamp(1,1000).to_string());
        args.push(f.offset.to_string());
        let mut stmt = self.0.prepare(&sql)?;
        let rijen = stmt.query_map(params_from_iter(args), |r| r.get::<_,String>(0))?;
        rijen.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    fn detail(&self, id: &str, bundel: bool) -> Result<Vec<Melding>> {
        let mut stmt = self.0.prepare(if bundel {
            "SELECT data FROM melding WHERE bundel=? ORDER BY tijd,id"
        } else { "SELECT data FROM melding WHERE id=?" })?;
        let rijen = stmt.query_map([id], |r| r.get::<_,String>(0))?;
        rijen.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }

    fn opruimen(&self, dagen: u32) -> Result<()> {
        let grens = Utc::now().timestamp_millis() - i64::from(dagen)*86_400_000;
        self.0.execute("DELETE FROM melding WHERE tijd < ?", [grens])?;
        Ok(())
    }

    fn stats(&self, uren: u32) -> Result<Stats> {
        let uren = uren.clamp(1,744);
        let nu = Utc::now().timestamp()/3600;
        let mut s = Stats { uren, per_dag_uur: vec![0;168], ..Stats::default() };
        let mut groepen: [BTreeMap<String,u64>;5] = Default::default();
        let mut stmt = self.0.prepare("SELECT tijd/3600000, json_extract(data,'$.discipline'),
            json_extract(data,'$.prio'), CAST(json_extract(data,'$.regio') AS TEXT),
            json_extract(data,'$.incident'), json_extract(data,'$.test'), count(*) FROM melding
            WHERE tijd>=? AND tijd<? GROUP BY 1,2,3,4,5,6")?;
        let mut rijen = stmt.query(params![(nu+1-i64::from(uren))*3600000,(nu+1)*3600000])?;
        while let Some(r) = rijen.next()? {
            let t = DateTime::from_timestamp(r.get::<_,i64>(0)?*3600,0).unwrap_or_default();
            let n = r.get::<_,i64>(6)? as u64;
            s.totaal += n;
            *groepen[0].entry(t.format("%Y-%m-%dT%H").to_string()).or_default() += n;
            let test: bool = r.get(5)?;
            if !test { s.per_dag_uur[t.weekday().num_days_from_monday() as usize*24+t.hour() as usize] += n as u32; }
            for (i,g) in groepen.iter_mut().enumerate().skip(1).take(if test { 2 } else { 4 }) {
                if let Some(k) = r.get::<_,Option<String>>(i)? { *g.entry(k).or_default() += n; }
            }
        }
        [s.per_uur,s.per_discipline,s.per_prio,s.per_regio,s.per_incident] =
            groepen.map(|g| g.into_iter().map(|(sleutel,aantal)| Telling { sleutel,aantal }).collect());
        for v in [&mut s.per_discipline,&mut s.per_regio,&mut s.per_incident] {
            v.sort_by_key(|t| std::cmp::Reverse(t.aantal));
        }
        Ok(s)
    }
}

pub fn lopend(db: &dyn Opslag, minuten: u32) -> Result<Vec<Inzet>> {
    let na = Utc::now() - chrono::Duration::minutes(minuten.clamp(1,180).into());
    let mut groepen = BTreeMap::<String,Vec<Melding>>::new();
    for m in db.meldingen(Filter { na: Some(na.to_rfc3339()), test: Some(false), limit: Some(400), ..Default::default() })? {
        groepen.entry(m.bundel.clone().unwrap_or_else(|| m.id.clone())).or_default().push(m);
    }
    let mut lijst: Vec<_> = groepen.into_iter().map(|(id,ms)| {
        let capcodes_n = ms.iter().flat_map(|m| &m.capcodes).collect::<BTreeSet<_>>().len() as u32;
        let disciplines: Vec<_> = ms.iter().map(|m| m.discipline.clone()).filter(|d| d!="onbekend")
            .collect::<BTreeSet<_>>().into_iter().collect();
        let groot = capcodes_n >= 8 || disciplines.len() >= 3 || ms.len() >= 6;
        Inzet { id, laatste: ms[0].clone(), begin: ms.last().unwrap().tijd.clone(),
            meldingen_n: ms.len() as u32, capcodes_n, disciplines, groot }
    }).collect();
    lijst.sort_by(|a,b| b.laatste.tijd.cmp(&a.laatste.tijd));
    Ok(lijst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bericht(tekst: &str, node: &str) -> Message {
        serde_json::from_value(serde_json::json!({
            "msg": tekst, "node":node, "received_at": Utc::now().to_rfc3339(),
            "capcodes":[9000100], "discipline":"brandweer", "prio":"high"
        })).unwrap()
    }

    #[test]
    fn archief() -> Result<()> {
        let mut db = Sqlite::open(":memory:")?;
        db.ingest(bericht("P 1 brand 1234AB Oefenstad","rtl"))?;
        db.ingest(bericht("P 1 brand 1234AB Oefenstad","serie"))?;
        let grens = db.laatste_id()?;
        db.ingest(bericht("P 2 water 1234AB Oefenstad","rtl"))?;
        let zoek = |s: &str| db.meldingen(Filter { zoek:Some(s.into()), ..Default::default() });
        assert_eq!(zoek("brand OF water")?.len(),2);
        assert_eq!(zoek("brand EN NIET water")?[0].nodes.len(),2);
        assert_eq!(zoek("P 1")?.len(),2);
        assert_eq!(zoek("P 2 EN water")?.len(),1);
        assert_eq!(db.meldingen(Filter { tot_id:Some(grens), ..Default::default() })?.len(),1);
        assert_eq!(db.detail("1",true)?.len(),2);
        assert_eq!(db.stats(24)?.totaal,2);
        assert_eq!(db.meldingen(Filter { offset:1,..Default::default() })?.len(),1);
        Ok(())
    }

    #[test]
    fn opruimen_verwijdert_index() -> Result<()> {
        let mut db = Sqlite::open(":memory:")?;
        let mut b = bericht("Verzonnen brand","rtl");
        b.received_at = (Utc::now()-chrono::Duration::days(8)).to_rfc3339();
        db.ingest(b)?;
        db.opruimen(7)?;
        assert_eq!(db.0.query_row("SELECT count(*) FROM zoek",[],|r| r.get::<_,i64>(0))?,0);
        Ok(())
    }
}
