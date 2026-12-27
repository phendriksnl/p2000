//! Tabel met een eigen SurrealQL-voorwaarde als live query (`/api/tabel`), vrije query's (`/api/query`),
//! kaartvensters per melding en een kleine kaart bij hover. Query's draaien op de server als een gebruiker
//! met alleen leesrechten.

use std::collections::BTreeMap;
use std::sync::mpsc::Sender;

use egui::{Color32, RichText};
use egui_extras::{Column, TableBuilder};
use p2000_model::api::{adres, Actie, Adres, LiveEvent, Melding, QueryUitkomst};
use p2000_model::Prio;
use serde_json::Value;
use walkers::{HttpTiles, Map, MapMemory, Plugin, Position, Projector};

use crate::app::{discipline_kleur, leesbaar, leesbaar_op, prio_kleur, tijd_kort, vers_kleur, Inbox};
use crate::geo::{self, Geocoder};

/// Wat de tabel en de query nodig hebben van de rest van de app.
pub struct Kaartzaken<'a> {
    pub geo: &'a mut Geocoder,
    pub tegels: &'a mut HttpTiles,
    pub tx: &'a Sender<Inbox>,
    pub popups: &'a mut Vec<KaartPopup>,
    pub basis: &'a str,
}

const VOORBEELDEN_WAAR: [(&str, &str); 7] = [
    ("Alles", ""),
    ("Brandweer met prio 1", "discipline = 'brandweer' AND prio = 'high'"),
    ("Ambulance A1", "discipline = 'ambulance' AND string::starts_with(tekst, 'A1')"),
    ("Tekst bevat 'Amsterdam'", "string::contains(string::lowercase(tekst), 'amsterdam')"),
    ("Capcode 1180000", "capcodes CONTAINS 1180000"),
    ("Met postcode", "postcode != NONE"),
    ("Sterk signaal (> -100 dBm)", "rssi > -100"),
];

const VOORBEELDEN_QUERY: [(&str, &str); 6] = [
    ("Per discipline (24 uur)", "SELECT discipline, count() AS aantal FROM melding\n  WHERE tijd > time::now() - 24h\n  GROUP BY discipline ORDER BY aantal DESC;"),
    ("Drukste capcodes", "SELECT capcode, count() AS aantal FROM (\n  SELECT capcodes AS capcode FROM melding SPLIT capcodes\n) GROUP BY capcode ORDER BY aantal DESC LIMIT 25;"),
    ("Per plaats (postcode)", "SELECT plaats, count() AS aantal FROM melding\n  WHERE plaats != NONE GROUP BY plaats ORDER BY aantal DESC LIMIT 25;"),
    ("Laatste 50", "SELECT tijd, discipline, prio, tekst FROM melding ORDER BY tijd DESC LIMIT 50;"),
    ("Nodes", "SELECT * FROM node;"),
    ("Schema", "INFO FOR TABLE melding;"),
];

/// Maximaal aantal rijen in de live tabel; oudere vallen eraf.
const MAX_RIJEN: usize = 2000;

enum Ws {
    Bezig(ewebsock::WsSender, ewebsock::WsReceiver),
    Open(#[allow(dead_code)] ewebsock::WsSender, ewebsock::WsReceiver),
    /// Verbroken; opnieuw verbinden op egui-tijd `f64`.
    Weg(f64, String),
    /// Fout in de query: wacht op een nieuwe.
    Fout(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kolom {
    Tijd,
    Discipline,
    Prio,
    Rssi,
    Adres,
    Tekst,
}

/// Kolommen in vaste volgorde; `Tabel::zichtbaar` bepaalt welke getoond worden.
const KOLOMMEN: [(Kolom, &str); 6] = [
    (Kolom::Tijd, "Tijd"),
    (Kolom::Discipline, "Discipline"),
    (Kolom::Prio, "Prio"),
    (Kolom::Rssi, "dBm"),
    (Kolom::Adres, "Adres"),
    (Kolom::Tekst, "Tekst"),
];

fn kolom_breedte(k: Kolom) -> Column {
    match k {
        Kolom::Tijd => Column::exact(72.0),
        Kolom::Discipline => Column::initial(90.0).at_least(60.0),
        Kolom::Prio => Column::initial(58.0).at_least(40.0),
        Kolom::Rssi => Column::initial(52.0).at_least(40.0),
        Kolom::Adres => Column::initial(230.0).at_least(80.0).clip(true),
        Kolom::Tekst => Column::remainder().at_least(120.0).clip(true),
    }
}

/// Minimale leesbare breedte per kolom, voor horizontale scroll op smalle schermen.
fn kolom_min(k: Kolom) -> f32 {
    match k {
        Kolom::Tijd => 76.0,
        Kolom::Discipline => 96.0,
        Kolom::Prio => 60.0,
        Kolom::Rssi => 54.0,
        Kolom::Adres => 230.0,
        Kolom::Tekst => 360.0,
    }
}

pub struct Tabel {
    /// Wat er in het invoerveld (eigen WHERE) staat.
    pub invoer: String,
    /// Vastgelegde eigen WHERE (toegepast bij Enter/▶), los van wat je typt.
    eigen_actief: String,
    /// De effectieve voorwaarde die nu live is (zijbalkfilter gecombineerd met de eigen WHERE).
    actief: Option<String>,
    ws: Option<Ws>,
    meldingen: Vec<Melding>,
    vers: BTreeMap<String, f64>,
    sortering: (Kolom, bool),
    geselecteerd: Option<String>,
    /// Snelle client-side tekstfilter op de geladen rijen.
    zoek_lokaal: String,
    /// Feedback-tijdstip voor CSV-kopie.
    csv_gekopieerd: Option<f64>,
    /// Zichtbare kolommen (zelfde volgorde als `KOLOMMEN`).
    pub zichtbaar: [bool; 6],
}

impl Tabel {
    pub fn new(invoer: String) -> Self {
        Self {
            eigen_actief: invoer.trim().to_string(),
            invoer,
            actief: None,
            ws: None,
            meldingen: Vec::new(),
            vers: BTreeMap::new(),
            sortering: (Kolom::Tijd, false),
            geselecteerd: None,
            zoek_lokaal: String::new(),
            csv_gekopieerd: None,
            zichtbaar: [true; 6],
        }
    }

    /// Effectieve voorwaarde: de zijbalkfilters gecombineerd met een eventuele eigen WHERE (AND).
    fn effectieve_waar(&self, filter_waar: &str) -> String {
        let eigen = self.eigen_actief.trim();
        match (filter_waar.trim(), eigen.is_empty()) {
            (f, true) => f.to_string(),
            ("true" | "", false) => eigen.to_string(),
            (f, false) => format!("({f}) AND ({eigen})"),
        }
    }

    fn verbind(&mut self, basis: &str, ctx: &egui::Context, waar: &str) {
        let url = format!("{}/api/tabel?waar={}", basis.replacen("http", "ws", 1), geo::urlencode(waar));
        let c = ctx.clone();
        self.ws = Some(match ewebsock::connect_with_wakeup(url, ewebsock::Options::default(), move || c.request_repaint()) {
            Ok((s, r)) => Ws::Bezig(s, r),
            Err(e) => Ws::Weg(ctx.input(|i| i.time) + 3.0, e),
        });
    }

    /// Nieuwe voorwaarde live zetten: tabel leegmaken en (opnieuw) verbinden.
    fn nieuw(&mut self, basis: &str, ctx: &egui::Context, waar: &str) {
        self.meldingen.clear();
        self.vers.clear();
        self.actief = Some(waar.to_string());
        self.verbind(basis, ctx, waar);
    }

    fn verwerk(&mut self, basis: &str, ctx: &egui::Context) {
        let nu = ctx.input(|i| i.time);
        let mut events = Vec::new();
        match &mut self.ws {
            Some(Ws::Bezig(_, rx) | Ws::Open(_, rx)) => {
                while let Some(e) = rx.try_recv() {
                    events.push(e);
                }
            }
            Some(Ws::Weg(t, _)) if nu >= *t => {
                // Zelfde voorwaarde opnieuw (niet leegmaken)
                let waar = self.actief.clone().unwrap_or_default();
                self.verbind(basis, ctx, &waar);
            }
            Some(Ws::Weg(t, _)) => ctx.request_repaint_after(std::time::Duration::from_secs_f64(*t - nu)),
            Some(Ws::Fout(_)) | None => {}
        }
        for e in events {
            match e {
                ewebsock::WsEvent::Opened => {
                    if let Some(Ws::Bezig(s, r)) = self.ws.take() {
                        self.ws = Some(Ws::Open(s, r));
                    }
                }
                ewebsock::WsEvent::Message(ewebsock::WsMessage::Text(t)) => match serde_json::from_str::<LiveEvent>(&t) {
                    Ok(LiveEvent::Rijen { meldingen }) => self.meldingen = meldingen,
                    Ok(LiveEvent::Fout { melding }) => self.ws = Some(Ws::Fout(melding)),
                    Ok(LiveEvent::Melding { actie: Actie::Verwijderd, melding }) => {
                        self.meldingen.retain(|m| m.id != melding.id)
                    }
                    Ok(LiveEvent::Melding { actie, melding }) => {
                        if let Some(m) = self.meldingen.iter_mut().find(|m| m.id == melding.id) {
                            *m = melding;
                        } else {
                            if actie == Actie::Nieuw {
                                self.vers.insert(melding.id.clone(), nu);
                            }
                            let pos = self.meldingen.partition_point(|m| m.tijd > melding.tijd);
                            self.meldingen.insert(pos, melding);
                            self.meldingen.truncate(MAX_RIJEN);
                        }
                    }
                    Ok(_) => {}
                    Err(e) => log::warn!("tabel: {e}"),
                },
                ewebsock::WsEvent::Message(_) => {}
                ewebsock::WsEvent::Error(e) => {
                    if !matches!(self.ws, Some(Ws::Fout(_))) {
                        self.ws = Some(Ws::Weg(nu + 3.0, e));
                    }
                }
                ewebsock::WsEvent::Closed => {
                    if !matches!(self.ws, Some(Ws::Fout(_))) {
                        self.ws = Some(Ws::Weg(nu + 3.0, "verbinding gesloten".into()));
                    }
                }
            }
        }
        self.vers.retain(|_, t| nu - *t < 30.0);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, k: &mut Kaartzaken<'_>, filter_waar: &str) {
        let ctx = ui.ctx().clone();
        // Volg de zijbalkfilters (plus een eventuele eigen WHERE): opnieuw verbinden als die veranderen.
        let effectief = self.effectieve_waar(filter_waar);
        if self.actief.as_deref() != Some(effectief.as_str()) {
            self.nieuw(k.basis, &ctx, &effectief);
        } else if self.ws.is_none() {
            self.verbind(k.basis, &ctx, &effectief);
        }
        self.verwerk(k.basis, &ctx);

        // Status + snel zoeken + kolommen + CSV
        let nu = ui.input(|i| i.time);
        let p = crate::stijl::Palet::van(ui);
        let volgorde = self.volgorde();
        let totaal_n = self.meldingen.len();
        let getoond_n = volgorde.len();
        ui.horizontal_wrapped(|ui| {
            let (kleur, tekst) = match &self.ws {
                Some(Ws::Open(..)) => (Color32::from_rgb(60, 200, 90), "live".to_string()),
                Some(Ws::Bezig(..)) | None => (Color32::from_rgb(235, 170, 30), "verbinden…".to_string()),
                Some(Ws::Weg(_, e)) => (Color32::from_rgb(220, 50, 50), format!("offline ({e})")),
                Some(Ws::Fout(_)) => (Color32::from_rgb(220, 50, 50), "fout in de query".to_string()),
            };
            crate::app::stip(ui, kleur);
            ui.label(tekst);
            ui.separator();
            let teller = if self.zoek_lokaal.trim().is_empty() {
                format!("{totaal_n} rijen")
            } else {
                format!("{getoond_n} / {totaal_n} rijen")
            };
            ui.label(teller);
            ui.separator();
            ui.add(
                egui::TextEdit::singleline(&mut self.zoek_lokaal)
                    .hint_text("🔎 filter rijen…")
                    .desired_width((ui.available_width() - 200.0).clamp(120.0, 220.0)),
            );
            if !self.zoek_lokaal.is_empty() && ui.small_button("✖").on_hover_text("zoekfilter wissen").clicked() {
                self.zoek_lokaal.clear();
            }
            ui.menu_button("Kolommen", |ui| {
                ui.horizontal(|ui| {
                    if ui.small_button("Compact").clicked() {
                        self.zichtbaar = [true, true, false, false, false, true];
                    }
                    if ui.small_button("Standaard").clicked() {
                        self.zichtbaar = [true, true, true, false, true, true];
                    }
                    if ui.small_button("Alles").clicked() {
                        self.zichtbaar = [true; 6];
                    }
                });
                ui.separator();
                for (i, (_, naam)) in KOLOMMEN.iter().enumerate() {
                    ui.checkbox(&mut self.zichtbaar[i], *naam);
                }
                if self.zichtbaar.iter().all(|z| !z) {
                    self.zichtbaar[5] = true; // minstens de tekstkolom
                }
            })
            .response
            .on_hover_text("kolommen tonen/verbergen");
            if !volgorde.is_empty() && ui.button("📋 CSV").on_hover_text("zichtbare rijen kopiëren als CSV").clicked() {
                let mut csv = String::from("tijd,discipline,prio,rssi,adres,tekst\n");
                let esc = |s: &str| {
                    if s.contains([',', '"', '\n', '\r']) {
                        format!("\"{}\"", s.replace('"', "\"\""))
                    } else {
                        s.to_string()
                    }
                };
                for &i in &volgorde {
                    let m = &self.meldingen[i];
                    let adr = adres(&m.tekst).map(|a| a.tekst()).unwrap_or_default();
                    let rssi = m.rssi.map(|r| format!("{r:.0}")).unwrap_or_default();
                    csv.push_str(&format!(
                        "{},{},{},{},{},{}\n",
                        esc(&m.tijd),
                        esc(&m.discipline),
                        esc(m.prio.as_str()),
                        rssi,
                        esc(&adr),
                        esc(&m.tekst),
                    ));
                }
                ui.ctx().copy_text(csv);
                self.csv_gekopieerd = Some(nu);
            }
            if let Some(t) = self.csv_gekopieerd {
                if nu - t < 2.5 {
                    crate::stijl::badge(ui, "CSV gekopieerd", p.groen, p.vlak2);
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(300));
                }
            }
        });

        // De filters komen nu uit de zijbalk; een eigen SurrealQL-WHERE kan er optioneel bij (AND)
        let mut toepassen = false;
        egui::CollapsingHeader::new("Geavanceerd: eigen WHERE").id_salt("tabel-eigen-where").show(ui, |ui| {
            ui.label(
                RichText::new("Extra SurrealQL-voorwaarde op `melding`, gecombineerd met de filters uit de zijbalk (AND). Leeg = alleen de zijbalk.")
                    .small()
                    .weak(),
            );
            ui.horizontal(|ui| {
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.invoer)
                        .code_editor()
                        .hint_text("bijv. rssi > -100 AND postcode != NONE")
                        .desired_width((ui.available_width() - 190.0).max(120.0)),
                );
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    toepassen = true;
                }
                if ui.button("▶ Toepassen").on_hover_text("Enter").clicked() {
                    toepassen = true;
                }
                ui.menu_button("Voorbeelden", |ui| {
                    for (naam, waar) in VOORBEELDEN_WAAR {
                        if ui.button(naam).on_hover_text(RichText::new(waar).monospace()).clicked() {
                            self.invoer = waar.to_string();
                            toepassen = true;
                            ui.close();
                        }
                    }
                });
            });
        });
        if toepassen {
            self.eigen_actief = self.invoer.trim().to_string();
            ctx.request_repaint();
        }
        if let Some(Ws::Fout(f)) = &self.ws {
            ui.label(RichText::new(f).monospace().color(ui.visuals().error_fg_color));
        }
        ui.separator();

        self.tabel(ui, k);
    }

    fn volgorde(&self) -> Vec<usize> {
        let q = self.zoek_lokaal.trim().to_lowercase();
        let mut idx: Vec<usize> = (0..self.meldingen.len())
            .filter(|&i| {
                if q.is_empty() {
                    return true;
                }
                let m = &self.meldingen[i];
                m.tekst.to_lowercase().contains(&q)
                    || m.discipline.to_lowercase().contains(&q)
                    || m.plaats.as_deref().is_some_and(|p| p.to_lowercase().contains(&q))
                    || m.incident.as_deref().is_some_and(|s| s.to_lowercase().contains(&q))
            })
            .collect();
        let (kolom, oplopend) = self.sortering;
        let m = &self.meldingen;
        let rang = |p: Prio| match p {
            Prio::High => 0,
            Prio::Medium => 1,
            Prio::Low => 2,
            Prio::Unknown => 3,
        };
        match kolom {
            Kolom::Tijd => idx.sort_by(|a, b| m[*a].tijd.cmp(&m[*b].tijd)),
            Kolom::Discipline => idx.sort_by(|a, b| m[*a].discipline.cmp(&m[*b].discipline)),
            Kolom::Prio => idx.sort_by_key(|i| rang(m[*i].prio)),
            Kolom::Rssi => idx.sort_by(|a, b| m[*a].rssi.unwrap_or(-999.0).total_cmp(&m[*b].rssi.unwrap_or(-999.0))),
            Kolom::Adres => idx.sort_by_cached_key(|i| adres(&m[*i].tekst).map(|a| a.tekst())),
            Kolom::Tekst => idx.sort_by(|a, b| m[*a].tekst.cmp(&m[*b].tekst)),
        }
        if !oplopend {
            idx.reverse();
        }
        idx
    }

    fn tabel(&mut self, ui: &mut egui::Ui, k: &mut Kaartzaken<'_>) {
        let nu = ui.input(|i| i.time);
        let volgorde = self.volgorde();
        if volgorde.is_empty() {
            ui.add_space(12.0);
            if matches!(self.ws, Some(Ws::Bezig(..)) | None) {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Live tabel laden…");
                });
            } else if !self.zoek_lokaal.trim().is_empty() {
                crate::stijl::lege_staat(ui, "Geen rijen gevonden", "Pas het tekstfilter hierboven aan of wis het.");
            } else {
                crate::stijl::lege_staat(ui, "Geen rijen", "Geen meldingen voor de huidige filters / WHERE-voorwaarde.");
            }
            return;
        }
        let adressen: Vec<Option<Adres>> = volgorde.iter().map(|i| adres(&self.meldingen[*i].tekst)).collect();
        // Alleen de aangevinkte kolommen (zelfde volgorde als KOLOMMEN)
        let zichtbaar: Vec<(Kolom, &'static str)> =
            KOLOMMEN.iter().enumerate().filter(|(i, _)| self.zichtbaar[*i]).map(|(_, (kol, naam))| (*kol, *naam)).collect();
        let mut sorteer = None;
        let mut klik = None;
        let mut popup = None;

        // Op smalle schermen (telefoon) horizontaal scrollen, anders is de tekst onleesbaar
        let smal = crate::stijl::smal(ui.ctx());
        let min_breedte: f32 = zichtbaar.iter().map(|(kol, _)| kolom_min(*kol)).sum::<f32>() + 24.0;
        egui::ScrollArea::horizontal().auto_shrink([false, false]).show(ui, |ui| {
            if smal {
                ui.set_min_width(min_breedte);
            }
        let mut tb = TableBuilder::new(ui)
            .id_salt("p2000-tabel")
            .striped(true)
            .resizable(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
        for (kol, _) in &zichtbaar {
            tb = tb.column(kolom_breedte(*kol));
        }
        tb.header(22.0, |mut h| {
            for (kol, naam) in &zichtbaar {
                h.col(|ui| {
                    let pijl = match self.sortering {
                        (kk, true) if kk == *kol => " ⏶",
                        (kk, false) if kk == *kol => " ⏷",
                        _ => "",
                    };
                    if ui.add(egui::Button::new(RichText::new(format!("{naam}{pijl}")).strong()).frame(false)).clicked() {
                        sorteer = Some(*kol);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(22.0, volgorde.len(), |mut row| {
                let i = row.index();
                let m = &self.meldingen[volgorde[i]];
                row.set_selected(self.geselecteerd.as_deref() == Some(&m.id));
                let vers = self.vers.get(&m.id).map(|t| (1.0 - (nu - t) / 30.0).clamp(0.0, 1.0) as f32);
                for (kol, _) in &zichtbaar {
                    match *kol {
                        Kolom::Tijd => {
                            row.col(|ui| {
                                if let Some(v) = vers {
                                    ui.painter().rect_filled(ui.max_rect(), 0.0, vers_kleur(ui).gamma_multiply(v * 0.6));
                                    ui.ctx().request_repaint();
                                }
                                ui.label(RichText::new(tijd_kort(&m.tijd)).monospace());
                            });
                        }
                        Kolom::Discipline => {
                            row.col(|ui| {
                                ui.label(RichText::new(format!("■ {}", m.discipline)).color(leesbaar(ui, discipline_kleur(&m.discipline))));
                            });
                        }
                        Kolom::Prio => {
                            row.col(|ui| {
                                if m.prio != Prio::Unknown {
                                    ui.label(RichText::new(m.prio.as_str()).color(leesbaar(ui, prio_kleur(m.prio))));
                                }
                            });
                        }
                        Kolom::Rssi => {
                            row.col(|ui| {
                                if let Some(r) = m.rssi {
                                    ui.label(RichText::new(format!("{r:.0}")).monospace().weak());
                                }
                            });
                        }
                        Kolom::Adres => {
                            row.col(|ui| {
                                if let Some(a) = &adressen[i] {
                                    let term = a.zoekterm();
                                    let knop = ui.add(egui::Button::new("🗺").small()).on_hover_text("kaart openen");
                                    let label = ui.add(egui::Label::new(a.tekst()).truncate().sense(egui::Sense::hover()));
                                    if knop.clicked() {
                                        popup = Some((m.clone(), a.clone()));
                                    }
                                    if knop.hovered() || label.hovered() {
                                        k.geo.vraag(std::iter::once(term.clone()), k.tx, ui.ctx());
                                    }
                                    let (geo, tegels) = (&*k.geo, &mut *k.tegels);
                                    let hover = |ui: &mut egui::Ui| mini_kaart(ui, geo, tegels, &term, &m.discipline);
                                    knop.on_hover_ui(hover);
                                    label.on_hover_ui(|ui| mini_kaart(ui, &*k.geo, &mut *k.tegels, &term, &m.discipline));
                                }
                            });
                        }
                        Kolom::Tekst => {
                            row.col(|ui| {
                                ui.add(egui::Label::new(&m.tekst).truncate());
                            });
                        }
                    }
                }
                if row.response().clicked() {
                    klik = Some(m.id.clone());
                }
            });
        });
        }); // ScrollArea::horizontal

        if let Some(kolom) = sorteer {
            self.sortering = match self.sortering {
                (k, opl) if k == kolom => (k, !opl),
                // Tijd en signaal: hoogste eerst; tekstkolommen: A-Z
                _ => (kolom, !matches!(kolom, Kolom::Tijd | Kolom::Rssi)),
            };
        }
        if let Some(id) = klik {
            self.geselecteerd = Some(id);
        }
        if let Some((m, a)) = popup {
            open_popup(k.popups, &m, a);
        }
        if self.meldingen.is_empty() && matches!(self.ws, Some(Ws::Open(..))) {
            ui.label("Geen meldingen die aan de voorwaarde voldoen (nog niet).");
        }
    }
}

/// Opent een kaartvenster voor een melding (of laat het bestaande staan).
pub fn open_popup(popups: &mut Vec<KaartPopup>, m: &Melding, a: Adres) {
    if popups.iter().any(|p| p.melding.id == m.id) {
        return;
    }
    let mut mem = MapMemory::default();
    let _ = mem.set_zoom(16.0);
    let volgnummer = popups.len();
    popups.push(KaartPopup { melding: m.clone(), adres: a, mem, gecentreerd: false, open: true, volgnummer });
}

/// Klein kaartje in een tooltip; vraagt de locatie zo nodig op (zie `Geocoder::vraag`).
fn mini_kaart(ui: &mut egui::Ui, geo: &Geocoder, tegels: &mut HttpTiles, term: &str, discipline: &str) {
    match (geo.positie(term), geo.naam(term)) {
        (Some(pos), naam) => {
            if let Some(Some(n)) = naam {
                ui.label(RichText::new(n).small());
            }
            let mut mem = MapMemory::default();
            mem.center_at(pos);
            let _ = mem.set_zoom(15.0);
            ui.allocate_ui(egui::vec2(280.0, 180.0), |ui| {
                ui.set_min_size(egui::vec2(280.0, 180.0));
                ui.add(
                    Map::new(Some(tegels), &mut mem, pos)
                        .zoom_gesture(false)
                        .panning(false)
                        .with_plugin(Speld { pos, kleur: discipline_kleur(discipline) }),
                );
            });
        }
        (None, Some(None)) => {
            ui.label(format!("Geen locatie gevonden voor “{term}”"));
        }
        (None, _) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("“{term}” zoeken…"));
            });
        }
    }
}

/// Eén marker.
struct Speld {
    pos: Position,
    kleur: Color32,
}

impl Plugin for Speld {
    fn run(self: Box<Self>, ui: &mut egui::Ui, _: &egui::Response, projector: &Projector, _: &MapMemory) {
        let p = projector.project(self.pos).to_pos2();
        ui.painter().circle(p, 8.0, self.kleur, egui::Stroke::new(2.5, Color32::BLACK));
    }
}

/// Venster met de kaart van één melding.
pub struct KaartPopup {
    melding: Melding,
    adres: Adres,
    mem: MapMemory,
    gecentreerd: bool,
    pub open: bool,
    volgnummer: usize,
}

impl KaartPopup {
    pub fn ui(&mut self, ctx: &egui::Context, geo: &mut Geocoder, tegels: &mut HttpTiles, tx: &Sender<Inbox>) {
        let term = self.adres.zoekterm();
        geo.vraag(std::iter::once(term.clone()), tx, ctx);
        let titel = RichText::new(format!("🗺 {} · {}", tijd_kort(&self.melding.tijd), self.adres.tekst()))
            .color(leesbaar_op(ctx.global_style().visuals.dark_mode, discipline_kleur(&self.melding.discipline)));
        let mut open = self.open;
        // Midden in beeld (niet over de kopbalk), volgende vensters iets verschoven
        let begin = ctx.content_rect().center() - egui::vec2(230.0, 190.0);
        egui::Window::new(titel)
            .default_pos(begin + egui::vec2(1.0, 1.0) * ((self.volgnummer % 8) as f32 * 24.0))
            .id(egui::Id::unique(("p2000-kaartpopup", &self.melding.id)))
            .open(&mut open)
            .default_size([460.0, 380.0])
            .resizable(true)
            .collapsible(true)
            .show(ctx, |ui| {
                ui.add(egui::Label::new(&self.melding.tekst).wrap());
                match (geo.positie(&term), geo.naam(&term)) {
                    (Some(pos), naam) => {
                        if !self.gecentreerd {
                            self.mem.center_at(pos);
                            self.gecentreerd = true;
                        }
                        ui.horizontal(|ui| {
                            if let Some(Some(n)) = naam {
                                ui.label(RichText::new(format!("PDOK: {n}")).small().weak());
                            }
                            if ui.small_button("+").on_hover_text("inzoomen").clicked() {
                                let _ = self.mem.set_zoom((self.mem.zoom() + 1.0).min(19.0));
                            }
                            if ui.small_button("-").on_hover_text("uitzoomen").clicked() {
                                let _ = self.mem.set_zoom((self.mem.zoom() - 1.0).max(5.0));
                            }
                            if ui.small_button("centreren").clicked() {
                                self.mem.center_at(pos);
                            }
                        });
                        let kleur = discipline_kleur(&self.melding.discipline);
                        ui.add(Map::new(Some(tegels), &mut self.mem, pos).double_click_to_zoom(true).with_plugin(Speld { pos, kleur }));
                    }
                    (None, Some(None)) => {
                        ui.label(format!("Geen locatie gevonden voor “{term}”."));
                    }
                    (None, _) => {
                        ui.spinner();
                    }
                }
            });
        self.open = open;
    }
}

/// Vrije SurrealQL (alleen lezen) met resultaten als tabel of JSON.
pub struct Query {
    pub invoer: String,
    bezig: bool,
    uitkomst: Option<Result<Vec<QueryUitkomst>, String>>,
}

impl Query {
    pub fn new(invoer: String) -> Self {
        Self { invoer, bezig: false, uitkomst: None }
    }

    pub fn antwoord(&mut self, r: Result<Vec<QueryUitkomst>, String>) {
        self.bezig = false;
        self.uitkomst = Some(r);
    }

    fn uitvoeren(&mut self, basis: &str, tx: &Sender<Inbox>, ctx: &egui::Context) {
        self.bezig = true;
        let mut req = ehttp::Request::post(format!("{basis}/api/query"), self.invoer.clone().into_bytes());
        req.headers.insert("Content-Type", "text/plain; charset=utf-8");
        let (tx, ctx) = (tx.clone(), ctx.clone());
        ehttp::fetch(req, move |r| {
            let r = r.and_then(|r| {
                if r.ok {
                    r.json::<Vec<QueryUitkomst>>().map_err(|e| e.to_string())
                } else {
                    Err(format!("{} {}: {}", r.status, r.status_text, r.text().unwrap_or_default()))
                }
            });
            let _ = tx.send(Inbox::Query(r));
            ctx.request_repaint();
        });
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, basis: &str, tx: &Sender<Inbox>) {
        let mut uitvoeren = false;
        ui.horizontal(|ui| {
            if ui.add_enabled(!self.bezig, egui::Button::new("▶ Uitvoeren")).on_hover_text("Ctrl+Enter").clicked() {
                uitvoeren = true;
            }
            ui.menu_button("Voorbeelden", |ui| {
                for (naam, q) in VOORBEELDEN_QUERY {
                    if ui.button(naam).clicked() {
                        self.invoer = q.to_string();
                        uitvoeren = true;
                        ui.close();
                    }
                }
            });
            if self.bezig {
                ui.spinner();
            }
            ui.label(RichText::new("SurrealQL, alleen lezen · tabellen: melding, node").small().weak());
        });
        ui.add(
            egui::TextEdit::multiline(&mut self.invoer)
                .code_editor()
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .hint_text("SELECT * FROM melding ORDER BY tijd DESC LIMIT 20;"),
        );
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
            uitvoeren = true;
        }
        if uitvoeren && !self.bezig && !self.invoer.trim().is_empty() {
            self.uitvoeren(basis, tx, ui.ctx());
        }
        ui.separator();

        egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| match &self.uitkomst {
            None => {
                ui.label(RichText::new("Nog geen resultaat.").weak());
            }
            Some(Err(e)) => {
                ui.label(RichText::new(e).monospace().color(ui.visuals().error_fg_color));
            }
            Some(Ok(v)) => {
                for (i, u) in v.iter().enumerate() {
                    ui.label(RichText::new(format!("Statement {}", i + 1)).strong());
                    match u {
                        QueryUitkomst::Fout(e) => {
                            ui.label(RichText::new(e).monospace().color(ui.visuals().error_fg_color));
                        }
                        QueryUitkomst::Ok(w) => resultaat(ui, i, w),
                    }
                    ui.add_space(8.0);
                }
            }
        });
    }
}

fn cel(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// Een lijst van objecten als tabel (kolommen = alle sleutels), anders JSON.
fn resultaat(ui: &mut egui::Ui, i: usize, v: &Value) {
    resultaat_in_volgorde(ui, i, v, &[]);
}

/// Als [`resultaat`], met eerst de kolommen in `volgorde` (SurrealDB sorteert de sleutels alfabetisch).
pub(crate) fn resultaat_in_volgorde(ui: &mut egui::Ui, i: usize, v: &Value, volgorde: &[String]) {
    let rijen = match v {
        Value::Array(a) if !a.is_empty() && a.iter().all(Value::is_object) => a,
        Value::Array(a) if a.is_empty() => {
            ui.label(RichText::new("(leeg)").weak());
            return;
        }
        v => {
            let tekst = serde_json::to_string_pretty(v).unwrap_or_default();
            ui.label(RichText::new(tekst).monospace());
            return;
        }
    };
    let mut kolommen: Vec<String> = volgorde.to_vec();
    for r in rijen {
        for k in r.as_object().into_iter().flat_map(|o| o.keys()) {
            if !kolommen.contains(k) && kolommen.len() < 30 {
                kolommen.push(k.clone());
            }
        }
    }
    ui.label(RichText::new(format!("{} rijen", rijen.len())).small().weak());
    ui.push_id(i, |ui| {
        let mut t = TableBuilder::new(ui).striped(true).resizable(true).vscroll(false);
        for _ in &kolommen {
            t = t.column(Column::auto().at_least(40.0).at_most(600.0).clip(true));
        }
        t.header(20.0, |mut h| {
            for k in &kolommen {
                h.col(|ui| {
                    ui.label(RichText::new(k).strong());
                });
            }
        })
        .body(|body| {
            body.rows(20.0, rijen.len(), |mut row| {
                let r = &rijen[row.index()];
                for k in &kolommen {
                    row.col(|ui| {
                        let tekst = cel(&r[k.as_str()]);
                        ui.add(egui::Label::new(RichText::new(tekst).monospace()).truncate());
                    });
                }
            });
        });
    });
}
