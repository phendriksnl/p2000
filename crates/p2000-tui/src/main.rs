//! Zelfstandige RTL-SDR-ontvanger en archieflezer voor de terminal.
mod udp;

use anyhow::Result;
use clap::Parser;
use crossterm::event::{self, Event, KeyCode as K, KeyEventKind, KeyModifiers};
use p2000_lokaal::{radio, Filter, Opslag, Sqlite};
use p2000_model::api::Melding;
use ratatui::{layout::{Constraint as C, Layout}, style::{Color, Style, Stylize},
    widgets::{Block, Paragraph, Row, Table, TableState, Wrap}, Frame};
use std::{net::{Ipv4Addr, SocketAddrV4}, sync::{Arc,Mutex}, time::{Duration,Instant}};

#[derive(Parser)]
#[command(version, about="P2000 • FLEX ontvangen of een lokaal archief bekijken")]
struct Args {
    /// Lokaal SQLite-bestand
    #[arg(long, default_value="p2000.db")]
    database: String,
    /// Alleen meelezen; open geen USB-apparaat en wijzig het archief niet
    #[arg(long, conflicts_with_all=["udp","gain","ppm","bewaar"])]
    lezen: bool,
    /// Frequentiecorrectie in ppm
    #[arg(long, default_value_t=0, allow_hyphen_values=true)]
    ppm: i32,
    /// Handmatige versterking in dB (anders automatisch)
    #[arg(long)]
    gain: Option<f32>,
    /// Verwijder oudere meldingen na dit aantal dagen (standaard alles bewaren)
    #[arg(long, value_parser=clap::value_parser!(u32).range(1..=3650))]
    bewaar: Option<u32>,
    /// Lokaal broadcastadres:poort voor JSON; met u aan/uit
    #[arg(long)]
    udp: Option<SocketAddrV4>,
    /// Lokaal IPv4-bronadres voor UDP
    #[arg(long, requires="udp")]
    bron: Option<Ipv4Addr>,
}

struct Status {
    radio: String,
    udp: Option<udp::Uit>,
    fouten: u64,
}
type Gedeeld = Arc<Mutex<Status>>;

fn ontvanger(mut db: Sqlite, a: Args, st: Gedeeld) {
    let mut opruiming = Instant::now();
    loop {
        let r = radio::luister(a.ppm,a.gain,|m| {
            if let Some(uit) = &mut st.lock().unwrap().udp { uit.bericht(&m); }
            if db.ingest(m).is_err() { st.lock().unwrap().fouten += 1; }
            if let Some(d) = a.bewaar {
                if opruiming.elapsed().as_secs() >= 3600 {
                    if db.opruimen(d).is_err() { st.lock().unwrap().fouten += 1; }
                    opruiming = Instant::now();
                }
            }
        },|m| st.lock().unwrap().radio = format!(
            "169,650 MHz • sync 1600/2:{} 3200/2:{} 1600/4:{} 3200/4:{} afwijkend:{}",
            m.f2_1600,m.f2_3200,m.f4_1600,m.f4_3200,m.afwijkend));
        if let Err(e) = r { st.lock().unwrap().radio = format!("USB: {e} • opnieuw over 5 s"); }
        std::thread::sleep(Duration::from_secs(5));
    }
}

#[derive(Default)]
struct Tabel {
    regels: Vec<Melding>,
    positie: usize,
    begin: usize,
    grens: Option<i64>,
    zoek: String,
    invoer: Option<String>,
    detail: bool,
    scroll: u16,
    pagina: usize,
}

impl Tabel {
    fn laad(&mut self, db: &Sqlite, hoogte: usize, id: i64) -> Result<()> {
        let hoogte = hoogte.clamp(1,500);
        self.pagina = hoogte;
        self.begin = self.begin.min(self.positie).max((self.positie+1).saturating_sub(hoogte));
        self.regels = db.meldingen(Filter {
            zoek: Some(self.zoek.clone()), limit: Some(hoogte as u32*2),
            offset: self.begin as u64, tot_id: Some(self.grens.unwrap_or(id)), ..Default::default()
        })?;
        self.positie = self.positie.min(self.begin+self.regels.len().saturating_sub(1));
        Ok(())
    }

    fn toets(&mut self, k: K, id: i64, st: &Gedeeld) -> bool {
        if let Some(s) = &mut self.invoer {
            match k {
                K::Esc => self.invoer = None,
                K::Enter => {
                    self.zoek = self.invoer.take().unwrap();
                    self.positie = 0;
                    self.grens = None;
                }
                K::Char(c) if s.len()+c.len_utf8()<=256 && !c.is_control() => s.push(c),
                K::Backspace => { s.pop(); }
                _ => {}
            }
            return true;
        }
        if k == K::Char('q') { return false; }
        if k == K::Char('u') {
            if let Some(uit) = &mut st.lock().unwrap().udp { uit.aan = !uit.aan; }
        }
        if self.detail {
            match k {
                K::Esc | K::Enter => self.detail = false,
                K::Down | K::Char('j') => self.scroll = self.scroll.saturating_add(1),
                K::Up | K::Char('k') => self.scroll = self.scroll.saturating_sub(1),
                _ => {}
            }
            return true;
        }
        let pagina = self.pagina;
        match k {
            K::Char('/') => self.invoer = Some(self.zoek.clone()),
            K::Esc => { self.zoek.clear(); self.positie = 0; self.grens = None; }
            K::Home | K::Char('g') => { self.positie = 0; self.grens = None; }
            K::Up | K::Char('k') => self.positie = self.positie.saturating_sub(1),
            K::PageUp => self.positie = self.positie.saturating_sub(pagina),
            K::Down | K::Char('j') | K::PageDown => {
                self.grens.get_or_insert(id);
                let stap = if k == K::PageDown { pagina } else { 1 };
                self.positie = (self.positie+stap).min(self.begin+self.regels.len().saturating_sub(1));
            }
            K::Enter if !self.regels.is_empty() => {
                self.grens.get_or_insert(id);
                self.detail = true;
                self.scroll = 0;
            }
            _ => {}
        }
        true
    }

    fn teken(&self, f: &mut Frame, st: &Status) {
        let [kop,net,inhoud,zoek,hulp] = Layout::vertical([C::Length(1),C::Length(1),C::Min(1),C::Length(1),C::Length(1)])
            .areas(f.area());
        let modus = if self.grens.is_some() { "PAUZE" } else { "LIVE" };
        f.render_widget(Paragraph::new(format!(" P2000  /  {modus}  •  {}",st.radio)).bold().black().on_yellow(),kop);
        let udp = st.udp.as_ref().map(|u| format!("UDP {} {} • {} verzonden • {} fouten",
            if u.aan { "AAN" } else { "uit" },u.doel,u.verzonden,u.fouten)).unwrap_or("UDP uit".into());
        f.render_widget(Paragraph::new(format!(" {udp}  |  opslagfouten: {}",st.fouten)).cyan(),net);
        let actief = self.positie.saturating_sub(self.begin);
        if let Some(m) = self.regels.get(actief).filter(|_| self.detail) {
            let caps = m.capcodes.iter().map(|c| format!("{c:07}")).collect::<Vec<_>>().join("  ");
            let rssi = m.rssi.map(|r| format!("{r:.1} dBm")).unwrap_or_else(|| "onbekend".into());
            let tekst = format!("\n  {}  •  {}  •  {}\n  {}\n\n  {}\n\n  Capcodes     {}\n  Ontvangers   {}\n  Soort        {}\n  RSSI         {}",
                tijd(m),m.discipline,m.prio.as_str(),m.plaats.as_deref().unwrap_or(""),schoon(&m.tekst),
                caps,m.nodes.join(", "),m.incident.as_deref().unwrap_or("onbekend"),rssi);
            self.scroll_grens(f,inhoud,tekst);
        } else if self.regels.is_empty() {
            f.render_widget(Paragraph::new(" Geen meldingen gevonden.").gray(),inhoud);
        } else {
            let breed = inhoud.width >= 76;
            let rijen = self.regels.iter().take(inhoud.height.saturating_sub(1) as usize).map(|m| {
                let kleur = match m.discipline.as_str() {
                    "brandweer" => Color::LightRed, "ambulance" => Color::Yellow,
                    "politie" => Color::LightBlue, "knrm" => Color::LightCyan, _ => Color::Gray,
                };
                let mut v = vec![tijd(m)];
                if breed { v.extend([m.discipline.clone(),m.prio.as_str().into()]); }
                v.push(schoon(&m.tekst));
                Row::new(v).fg(kleur)
            });
            let (titels,breedtes) = if breed {
                (vec!["Datum en tijd","Discipline","Prio","Melding"],vec![C::Length(19),C::Length(11),C::Length(7),C::Min(1)])
            } else { (vec!["Datum en tijd","Melding"],vec![C::Length(19),C::Min(1)]) };
            let tabel = Table::new(rijen,breedtes).header(Row::new(titels).bold())
                .row_highlight_style(Style::new().white().on_blue().bold()).highlight_symbol("› ");
            f.render_stateful_widget(tabel,inhoud,&mut TableState::default().with_selected(Some(actief)));
        }
        let filter = self.invoer.as_ref().unwrap_or(&self.zoek);
        let nr = if self.regels.is_empty() { 0 } else { self.positie+1 };
        f.render_widget(Paragraph::new(format!(" #{nr}   / {filter}{}",if self.invoer.is_some() {"▏"} else {""})).yellow(),zoek);
        let tekst = if self.invoer.is_some() { " Enter zoeken • Esc annuleren • EN / OF / NIET" }
            else if self.detail { " ↑↓ scrollen • Enter/Esc terug • q afsluiten" }
            else { " ↑↓ PgUp/PgDn • g live • / zoeken • Esc reset • Enter details • u UDP • q uit" };
        f.render_widget(Paragraph::new(tekst).black().on_cyan(),hulp);
    }

    fn scroll_grens(&self, f: &mut Frame, vak: ratatui::layout::Rect, tekst: String) {
        let breedte = vak.width.saturating_sub(2).max(1) as usize;
        let regels: usize = tekst.lines().map(|l| l.chars().count().max(1).div_ceil(breedte)).sum();
        let eind = regels.saturating_sub(vak.height.saturating_sub(2) as usize);
        f.render_widget(Paragraph::new(tekst).block(Block::bordered().title(" Melding "))
            .wrap(Wrap { trim:false }).scroll((self.scroll.min(eind as u16),0)),vak);
    }
}

fn tijd(m: &Melding) -> String {
    chrono::DateTime::parse_from_rfc3339(&m.tijd).map(|t|
        t.with_timezone(&chrono::Local).format("%d-%m-%Y %H:%M:%S").to_string()).unwrap_or_default()
}

fn schoon(s: &str) -> String { s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect() }

fn run(db: Sqlite, st: Gedeeld) -> Result<()> {
    let mut terminal = ratatui::init();
    let mut tabel = Tabel::default();
    loop {
        let hoogte = terminal.size()?.height.saturating_sub(5) as usize;
        let id = db.laatste_id()?;
        tabel.laad(&db,hoogte,id)?;
        terminal.draw(|f| tabel.teken(f,&st.lock().unwrap()))?;
        if event::poll(Duration::from_millis(750))? {
            if let Event::Key(k) = event::read()? {
                if k.kind == KeyEventKind::Release { continue; }
                if (k.modifiers.contains(KeyModifiers::CONTROL) && k.code == K::Char('c'))
                    || !tabel.toets(k.code,id,&st) { break; }
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let a = Args::parse();
    anyhow::ensure!((-200..=200).contains(&a.ppm) && a.gain.is_none_or(|g| (0.0..=52.5).contains(&g)),
        "controleer ppm (-200..200) en gain (0..52,5 dB)");
    let udp = a.udp.map(|doel| udp::Uit::nieuw(doel,a.bron.unwrap_or(Ipv4Addr::UNSPECIFIED),true)).transpose()?;
    let st = Arc::new(Mutex::new(Status { radio: if a.lezen { "archief • alleen lezen" } else { "USB openen…" }.into(),
        udp, fouten: 0 }));
    let schrijver = if a.lezen { None } else { Some(Sqlite::open(&a.database)?) };
    let db = Sqlite::lezer(&a.database)?;
    if let Some(s) = schrijver {
        if let Some(d) = a.bewaar { s.opruimen(d)?; }
        let status = st.clone();
        std::thread::spawn(move || ontvanger(s,a,status));
    }
    let r = run(db,st);
    ratatui::restore();
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bladeren_terwijl_nieuwe_berichten_binnenkomen() -> Result<()> {
        let mut db = Sqlite::open(":memory:")?;
        let st = Arc::new(Mutex::new(Status { radio:String::new(),udp:None,fouten:0 }));
        let mut t = Tabel::default();
        let bericht = |nr| serde_json::from_value(serde_json::json!({
            "msg":format!("Proefstad melding {nr}"),"node":"demo","received_at":"2026-01-02T03:04:05Z",
            "discipline":"onbekend","prio":"unknown"
        })).unwrap();
        for nr in 1..=15 { db.ingest(bericht(nr))?; }
        t.laad(&db,4,15)?;
        t.toets(K::PageDown,15,&st);
        db.ingest(bericht(16))?;
        t.laad(&db,4,16)?;
        assert_eq!(t.regels[t.positie-t.begin].id,"11");
        t.toets(K::PageDown,16,&st);
        t.laad(&db,4,16)?;
        assert_eq!(t.regels[t.positie-t.begin].id,"7");
        t.toets(K::Home,16,&st);
        t.laad(&db,4,16)?;
        assert_eq!(t.regels[0].id,"16");
        Ok(())
    }
}
