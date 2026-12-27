//! Tab "API": uitgebreide, interactieve documentatie voor REST, Live (WebSocket/SSE),
//! Query Builder / SurrealQL, MCP (AI-agents), Push en deelpagina's.
//! Houd dit gelijk met `p2000_model::api` en `p2000-web` (`main.rs`, `db.rs`, `mcp.rs`).

use std::sync::mpsc::Sender;

use egui::{Color32, RichText, Stroke};
use p2000_model::regio;

use crate::app::Inbox;
use crate::geo;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sectie {
    Start,
    Speeltuin,
    Rest,
    Live,
    Query,
    Mcp,
    Push,
}

const SECTIES: [(Sectie, &str); 7] = [
    (Sectie::Start, "Overzicht"),
    (Sectie::Speeltuin, "Speeltuin"),
    (Sectie::Rest, "REST"),
    (Sectie::Live, "Live (WS/SSE)"),
    (Sectie::Query, "Query & Builder"),
    (Sectie::Mcp, "MCP (AI)"),
    (Sectie::Push, "Push & Delen"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Taal {
    Cli,
    Js,
    Python,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpeelEndpoint {
    Meldingen,
    Stats,
    Lopend,
    Nodes,
    Helikopters,
    Verkeer,
    Waarschuwingen,
    Kazernes,
    Ziekenhuizen,
    Politie,
    Redding,
    Rss,
    Metrics,
    Mcp,
    Eigen,
}

impl SpeelEndpoint {
    const ALLE: [(Self, &'static str, &'static str); 15] = [
        (Self::Meldingen, "Meldingen", "/api/meldingen"),
        (Self::Stats, "Statistiek", "/api/stats"),
        (Self::Lopend, "Nu bezig", "/api/lopend"),
        (Self::Nodes, "Ontvangers", "/api/nodes"),
        (Self::Helikopters, "Helikopters", "/api/helikopters"),
        (Self::Verkeer, "Verkeer", "/api/verkeer"),
        (Self::Waarschuwingen, "KNMI-alerts", "/api/waarschuwingen"),
        (Self::Kazernes, "Kazernes", "/api/kazernes"),
        (Self::Ziekenhuizen, "Ziekenhuizen", "/api/ziekenhuizen"),
        (Self::Politie, "Politie", "/api/politie"),
        (Self::Redding, "KNRM/redding", "/api/redding"),
        (Self::Rss, "RSS-feed", "/api/rss"),
        (Self::Metrics, "Metrics", "/api/metrics"),
        (Self::Mcp, "MCP info", "/mcp"),
        (Self::Eigen, "Eigen pad", ""),
    ];
}

pub struct ApiDocs {
    sectie: Sectie,
    taal: Taal,
    /// Zoekfilter op de REST-sectie.
    rest_zoek: String,
    /// Zoekfilter in het Melding-veldenschema.
    schema_zoek: String,
    /// Actieve aanvraag + starttijd (egui-tijd) voor responstijd in ms.
    bezig: Option<(String, f64)>,
    /// Laatste uitgevoerde GET: (url, resultaat, duur_ms).
    uitkomst: Option<(String, Result<String, String>, Option<u64>)>,
    /// Interactieve speeltuin-instellingen.
    speel_ep: SpeelEndpoint,
    speel_limit: usize,
    speel_regio: u8,
    speel_disc: String,
    speel_prio: String,
    speel_zoek: String,
    speel_geen_test: bool,
    speel_uren: u32,
    speel_minuten: u32,
    eigen_pad: String,
    /// Feedback-melding na kopiëren.
    gekopieerd: Option<(String, f64)>,
}

impl Default for ApiDocs {
    fn default() -> Self {
        Self {
            sectie: Sectie::Start,
            taal: Taal::Cli,
            rest_zoek: String::new(),
            schema_zoek: String::new(),
            bezig: None,
            uitkomst: None,
            speel_ep: SpeelEndpoint::Meldingen,
            speel_limit: 10,
            speel_regio: 0,
            speel_disc: String::new(),
            speel_prio: String::new(),
            speel_zoek: String::new(),
            speel_geen_test: true,
            speel_uren: 24,
            speel_minuten: 30,
            eigen_pad: "/api/meldingen?limit=10&test=false".into(),
            gekopieerd: None,
        }
    }
}

impl ApiDocs {
    pub fn antwoord(&mut self, url: String, r: Result<String, String>) {
        let duur_ms = self.bezig.as_ref().and_then(|(u, start)| {
            if u == &url {
                // We weten hier de huidige egui-tijd niet; `ui()` rekent die niet opnieuw uit, dus we meten via web/std.
                let _ = start;
                None
            } else {
                None
            }
        });
        if self.bezig.as_ref().is_some_and(|(u, _)| u == &url) {
            self.bezig = None;
        }
        self.uitkomst = Some((url, r, duur_ms));
    }

    fn kopieer(&mut self, ctx: &egui::Context, tekst: String, label: &str) {
        ctx.copy_text(tekst);
        let nu = ctx.input(|i| i.time);
        self.gekopieerd = Some((format!("{label} gekopieerd"), nu));
    }

    fn voer_uit(&mut self, basis: &str, pad: &str, tx: &Sender<Inbox>, ctx: &egui::Context) {
        let url = format!("{basis}{pad}");
        let nu = ctx.input(|i| i.time);
        self.bezig = Some((url.clone(), nu));
        let (tx, ctx, u) = (tx.clone(), ctx.clone(), url.clone());
        ehttp::fetch(ehttp::Request::get(&url), move |r| {
            let res = match r {
                Ok(resp) if resp.ok => Ok(resp.text().unwrap_or_default().to_string()),
                Ok(resp) => Err(format!("{} {}", resp.status, resp.status_text)),
                Err(e) => Err(e),
            };
            let _ = tx.send(Inbox::ApiRun { url: u.clone(), r: res });
            ctx.request_repaint();
        });
    }

    /// Bouwt het live GET-pad vanuit de speeltuin-instellingen.
    fn speel_pad(&self) -> String {
        match self.speel_ep {
            SpeelEndpoint::Meldingen | SpeelEndpoint::Rss => {
                let mut qs = Vec::new();
                if self.speel_limit > 0 {
                    qs.push(format!("limit={}", self.speel_limit));
                }
                if self.speel_regio > 0 {
                    qs.push(format!("regio={}", self.speel_regio));
                }
                if !self.speel_disc.is_empty() {
                    qs.push(format!("discipline={}", self.speel_disc));
                }
                if !self.speel_prio.is_empty() {
                    qs.push(format!("prio={}", self.speel_prio));
                }
                if !self.speel_zoek.trim().is_empty() {
                    qs.push(format!("zoek={}", geo::urlencode(self.speel_zoek.trim())));
                }
                if self.speel_geen_test {
                    qs.push("test=false".into());
                }
                let ep = if self.speel_ep == SpeelEndpoint::Rss { "/api/rss" } else { "/api/meldingen" };
                if qs.is_empty() { ep.into() } else { format!("{ep}?{}", qs.join("&")) }
            }
            SpeelEndpoint::Stats => format!("/api/stats?uren={}", self.speel_uren),
            SpeelEndpoint::Lopend => format!("/api/lopend?minuten={}", self.speel_minuten),
            SpeelEndpoint::Nodes => "/api/nodes".into(),
            SpeelEndpoint::Helikopters => "/api/helikopters".into(),
            SpeelEndpoint::Verkeer => "/api/verkeer".into(),
            SpeelEndpoint::Waarschuwingen => "/api/waarschuwingen".into(),
            SpeelEndpoint::Kazernes => "/api/kazernes".into(),
            SpeelEndpoint::Ziekenhuizen => "/api/ziekenhuizen".into(),
            SpeelEndpoint::Politie => "/api/politie".into(),
            SpeelEndpoint::Redding => "/api/redding".into(),
            SpeelEndpoint::Metrics => "/api/metrics".into(),
            SpeelEndpoint::Mcp => "/mcp".into(),
            SpeelEndpoint::Eigen => {
                let p = self.eigen_pad.trim();
                if p.starts_with('/') { p.into() } else { format!("/{p}") }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, basis: &str, tx: &Sender<Inbox>) {
        let ctx = ui.ctx().clone();
        let ws = basis.replacen("http", "ws", 1);
        let p = crate::stijl::Palet::van(ui);
        let nu = ui.input(|i| i.time);

        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            crate::stijl::pagina_kop(ui, "API & koppelingen", None);
            if let Some((msg, t)) = &self.gekopieerd {
                if nu - *t < 2.5 {
                    crate::stijl::badge(ui, msg, p.groen, p.vlak2);
                    ctx.request_repaint_after(std::time::Duration::from_millis(300));
                }
            }
        });
        ui.label(
            RichText::new("Open zonder sleutel · JSON / RSS / SSE / WebSocket / MCP · CORS open · tijden in RFC 3339 (UTC)")
                .small()
                .color(p.zacht),
        );
        ui.add_space(6.0);

        // Subsecties als duidelijke pill-tabs
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 5.0);
            for (s, naam) in SECTIES {
                let actief = self.sectie == s;
                let bg = if actief { p.accent_bg } else { p.vlak };
                let rand = if actief { Stroke::new(1.0, p.accent) } else { Stroke::new(1.0, p.rand) };
                let fg = if actief { p.accent } else { p.tekst };
                if ui
                    .add(egui::Button::new(RichText::new(naam).strong().color(fg)).fill(bg).stroke(rand).corner_radius(8.0))
                    .clicked()
                {
                    self.sectie = s;
                }
            }
        });
        ui.separator();

        let mut draai: Option<String> = None;
        let mut sluit_uitkomst = false;
        let mut kopieer_actie: Option<(String, &'static str)> = None;

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(960.0));
            ui.add_space(4.0);
            match self.sectie {
                Sectie::Start => self.start(ui, basis, &mut draai, &mut sluit_uitkomst, &mut kopieer_actie),
                Sectie::Speeltuin => self.speeltuin(ui, basis, &mut draai, &mut sluit_uitkomst, &mut kopieer_actie),
                Sectie::Rest => self.rest(ui, basis, &mut draai, &mut sluit_uitkomst, &mut kopieer_actie),
                Sectie::Live => self.live(ui, &ws, basis, &mut kopieer_actie),
                Sectie::Query => self.query(ui, basis, &mut draai, &mut sluit_uitkomst, &mut kopieer_actie),
                Sectie::Mcp => self.mcp(ui, basis, &mut draai, &mut sluit_uitkomst, &mut kopieer_actie),
                Sectie::Push => push(ui, basis, &mut kopieer_actie),
            }
            ui.add_space(24.0);
        });

        if sluit_uitkomst {
            self.uitkomst = None;
        }
        if let Some((tekst, label)) = kopieer_actie {
            self.kopieer(&ctx, tekst, label);
        }
        if let Some(pad) = draai {
            self.voer_uit(basis, &pad, tx, &ctx);
        }
    }

    // --- 1. Overzicht ---

    fn start(
        &mut self,
        ui: &mut egui::Ui,
        basis: &str,
        draai: &mut Option<String>,
        sluit: &mut bool,
        kop: &mut Option<(String, &'static str)>,
    ) {
        let p = crate::stijl::Palet::van(ui);
        let kpis = [
            ("Authenticatie", "Geen".to_string(), p.groen, Some("direct open te lezen".to_string())),
            ("Realtime", "WS + SSE".to_string(), p.accent, Some("/api/live · /api/sse".to_string())),
            ("Query's", "JSON + SQL".to_string(), p.tekst, Some("Builder & SurrealQL".to_string())),
            ("AI / MCP", "/mcp".to_string(), crate::app::amber(ui), Some("7 read-only tools".to_string())),
        ];
        crate::stijl::kpi_rij(ui, "api_kpis", &kpis);

        kaart(ui, "Snel starten", |ui| {
            ui.label("Alle lees-endpoints zijn vrij te gebruiken zonder API-sleutel. Probeer er hieronder direct één uit of open de Speeltuin om eigen parameters te klikken.");
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("▶ Open API-speeltuin").strong().color(p.accent))
                            .fill(p.accent_bg)
                            .stroke(Stroke::new(1.0, p.accent)),
                    )
                    .clicked()
                {
                    self.sectie = Sectie::Speeltuin;
                }
                if ui.button("MCP voor AI-agents").clicked() {
                    self.sectie = Sectie::Mcp;
                }
                if ui.button("Live stream (WS/SSE)").clicked() {
                    self.sectie = Sectie::Live;
                }
            });
            ui.add_space(6.0);
            code_met_kopie(ui, basis, "Basis-URL", kop);
            ui.add_space(4.0);
            self.voorbeeld(ui, basis, "/api/meldingen?limit=5&test=false", draai, sluit, kop);
            self.voorbeeld(ui, basis, "/api/nodes", draai, sluit, kop);
        });

        kaart(ui, "De melding (JSON-schema)", |ui| {
            ui.label(
                "Elk P2000-bericht wordt één melding. Komt dezelfde tekst binnen 3 minuten nog eens binnen (andere \
                 ontvanger of capcode), dan wordt die samengevoegd: `capcodes`/`nodes` groeien mee en je krijgt live een `bijgewerkt`.",
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.schema_zoek)
                        .hint_text("🔎 filter velden (bijv. locatie, weer, bundel)…")
                        .desired_width((ui.available_width() - 36.0).clamp(140.0, 320.0)),
                );
                if !self.schema_zoek.is_empty() && ui.small_button("✖").clicked() {
                    self.schema_zoek.clear();
                }
            });
            const SCHEMA: &[(&str, &str, &str)] = &[
                ("id", "string", "unieke sleutel van de melding"),
                ("tijd", "string", "eerste ontvangst, RFC 3339 UTC"),
                ("tekst", "string", "de berichttekst zoals uitgezonden"),
                ("capcodes", "[int]", "capcodes (7 cijfers, toon met voorloopnullen: 0120101)"),
                ("eenheden", "[object]", "per bekende capcode: capcode, discipline, regio, plaats, omschrijving"),
                ("incident", "string?", "soort incident (40 soorten), bijv. woningbrand, reanimatie, ambulancerit"),
                ("ziekenhuis", "string?", "bestemming als de tekst een ziekenhuiscode bevat (LUMC, RDGG, …)"),
                ("bundel", "string?", "incident-id waar de melding bij hoort; alle meldingen: GET /api/bundel/<id>"),
                ("bundel_n", "int?", "aantal meldingen in die bundel"),
                ("weer", "object?", "weer bij binnenkomst (Open-Meteo): temp, neerslag_mm, wind_kmh, windstoten_kmh, windrichting, code"),
                ("locatie", "object?", "plek (PDOK): lat, lon, precisie (adres/postcode/weg/woonplaats), naam, woonplaats, gemeente, provincie"),
                ("discipline", "string", "ambulance · brandweer · politie · knrm · onbekend"),
                ("prio", "string", "high (A0/A1/P1) · medium (A2/P2) · low (B/P3) · unknown"),
                ("regio", "int?", "veiligheidsregio 1–25, afgeleid uit plaats of eenheidsnummer"),
                ("test", "bool", "testoproep of proefalarm (TESTOPROEP MOB e.d.)"),
                ("plaats / postcode", "string?", "plaats en postcode uit de tekst, als aanwezig"),
                ("soort", "string", "FLEX-berichttype: alpha, numeric, …"),
                ("nodes / rssi / beschadigd", "", "ontvangers · beste signaalsterkte (dBm) · bitfouten gezien"),
            ];
            let q = self.schema_zoek.trim().to_lowercase();
            let gefilterd: Vec<(&str, &str, &str)> = SCHEMA
                .iter()
                .copied()
                .filter(|(n, t, u)| q.is_empty() || n.to_lowercase().contains(&q) || t.to_lowercase().contains(&q) || u.to_lowercase().contains(&q))
                .collect();
            if gefilterd.is_empty() {
                ui.label(RichText::new("Geen velden gevonden voor dit filter.").small().weak());
            } else {
                velden(ui, "api_melding", &gefilterd);
            }
        });

        kaart(ui, "Goed om te weten", |ui| {
            for t in [
                "Discipline, prioriteit, plaats en regio zijn afgeleid uit de tekst (regels/heuristiek) en kunnen ernaast zitten.",
                "Testoproepen staan erin met test = true; laat ze weg met test=false.",
                "P2000 is openbaar uitgezonden informatie; ga zorgvuldig om met berichten over personen.",
                "Liever één WebSocket (/api/live) of /api/sse dan elke seconde pollen.",
            ] {
                ui.label(format!("• {t}"));
            }
        });
    }

    // --- 2. Interactieve Speeltuin ---

    fn speeltuin(
        &mut self,
        ui: &mut egui::Ui,
        basis: &str,
        draai: &mut Option<String>,
        sluit: &mut bool,
        kop: &mut Option<(String, &'static str)>,
    ) {
        let p = crate::stijl::Palet::van(ui);
        kaart(ui, "Interactieve API-speeltuin", |ui| {
            ui.label(RichText::new("Kies een endpoint, klik parameters aan en test het antwoord direct live.").small().color(p.zacht));
            ui.add_space(6.0);

            ui.label(RichText::new("1. Kies endpoint").strong());
            ui.horizontal_wrapped(|ui| {
                for (ep, naam, _) in SpeelEndpoint::ALLE {
                    let actief = self.speel_ep == ep;
                    let bg = if actief { p.accent_bg } else { p.vlak2 };
                    let rand = if actief { Stroke::new(1.0, p.accent) } else { Stroke::new(1.0, p.rand) };
                    let fg = if actief { p.accent } else { p.tekst };
                    if ui
                        .add(egui::Button::new(RichText::new(naam).small().color(fg)).fill(bg).stroke(rand).corner_radius(7.0))
                        .clicked()
                    {
                        self.speel_ep = ep;
                    }
                }
            });

            ui.add_space(8.0);
            match self.speel_ep {
                SpeelEndpoint::Meldingen | SpeelEndpoint::Rss => {
                    ui.label(RichText::new("2. Parameters").strong());
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Aantal:");
                        for n in [5usize, 10, 25, 50, 100] {
                            ui.selectable_value(&mut self.speel_limit, n, n.to_string());
                        }
                        ui.checkbox(&mut self.speel_geen_test, "zonder testoproepen");
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Discipline:");
                        for (val, lbl) in [("", "alle"), ("ambulance", "ambulance"), ("brandweer", "brandweer"), ("politie", "politie"), ("knrm", "knrm")] {
                            let aan = self.speel_disc == val;
                            if ui.selectable_label(aan, lbl).clicked() {
                                self.speel_disc = val.into();
                            }
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Prio:");
                        for (val, lbl) in [("", "alle"), ("high", "high (A1/P1)"), ("medium", "medium (A2/P2)"), ("low", "low (B/P3)")] {
                            let aan = self.speel_prio == val;
                            if ui.selectable_label(aan, lbl).clicked() {
                                self.speel_prio = val.into();
                            }
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label("Regio:");
                        let r_naam = if self.speel_regio == 0 {
                            "Heel Nederland".to_string()
                        } else {
                            format!("{} — {}", self.speel_regio, regio::naam(self.speel_regio))
                        };
                        egui::ComboBox::from_id_salt("speel_regio").selected_text(r_naam).show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.speel_regio, 0, "Heel Nederland");
                            for (nr, naam) in regio::alle() {
                                ui.selectable_value(&mut self.speel_regio, nr, format!("{nr} — {naam}"));
                            }
                        });
                        ui.label("Zoek:");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.speel_zoek)
                                .hint_text("bijv. gebouwbrand OR reanimatie")
                                .desired_width((ui.available_width() - 20.0).clamp(150.0, 260.0)),
                        );
                    });
                }
                SpeelEndpoint::Stats => {
                    ui.label(RichText::new("2. Periode (uren)").strong());
                    ui.horizontal_wrapped(|ui| {
                        for (u, lbl) in [(6u32, "6 uur"), (24, "24 uur"), (72, "3 dagen"), (168, "7 dagen"), (720, "30 dagen")] {
                            ui.selectable_value(&mut self.speel_uren, u, lbl);
                        }
                    });
                }
                SpeelEndpoint::Lopend => {
                    ui.label(RichText::new("2. Tijdvenster (minuten)").strong());
                    ui.horizontal_wrapped(|ui| {
                        for (m, lbl) in [(15u32, "15 min"), (30, "30 min"), (60, "60 min"), (180, "3 uur")] {
                            ui.selectable_value(&mut self.speel_minuten, m, lbl);
                        }
                    });
                }
                SpeelEndpoint::Eigen => {
                    ui.label(RichText::new("2. Eigen GET-pad").strong());
                    ui.add(
                        egui::TextEdit::singleline(&mut self.eigen_pad)
                            .hint_text("/api/meldingen?limit=10")
                            .desired_width(ui.available_width()),
                    );
                }
                _ => {
                    ui.label(RichText::new("Dit endpoint heeft geen verplichte parameters — direct klaar om uit te voeren.").small().weak());
                }
            }

            let pad = self.speel_pad();
            let url = format!("{basis}{pad}");
            ui.add_space(8.0);
            ui.label(RichText::new("3. Aanroep & resultaat").strong());
            egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(8.0).inner_margin(10).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(&url).monospace().size(13.0).color(p.accent)).wrap());
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    let bezig = self.bezig.as_ref().is_some_and(|(u, _)| u == &url);
                    if bezig {
                        ui.spinner();
                    } else if ui
                        .add(
                            egui::Button::new(RichText::new("▶ Voer uit").strong().color(crate::app::leesbaar(ui, p.groen)))
                                .fill(p.vlak2)
                                .stroke(Stroke::new(1.0, p.groen)),
                        )
                        .clicked()
                    {
                        *draai = Some(pad.clone());
                    }
                    if ui.small_button("📋 URL").clicked() {
                        *kop = Some((url.clone(), "URL"));
                    }
                    if ui.small_button("📋 curl").clicked() {
                        *kop = Some((format!("curl -s '{url}'"), "curl"));
                    }
                    if ui.small_button("📋 JS fetch").clicked() {
                        *kop = Some((format!("const res = await fetch('{url}');\nconsole.log(await res.json());"), "JS fetch"));
                    }
                    if ui.small_button("📋 Python").clicked() {
                        *kop = Some((format!("import urllib.request, json\ndata = json.load(urllib.request.urlopen('{url}'))\nprint(data)"), "Python"));
                    }
                });
            });
            if let Some((u, r, duur)) = &self.uitkomst {
                if *u == url {
                    resultaat(ui, r, *duur, sluit, kop);
                }
            }
        });
    }

    // --- 3. REST ---

    fn rest(
        &mut self,
        ui: &mut egui::Ui,
        basis: &str,
        draai: &mut Option<String>,
        sluit: &mut bool,
        kop: &mut Option<(String, &'static str)>,
    ) {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.rest_zoek)
                    .hint_text("🔎 filter endpoints (bijv. rss, kaart, stats, metrics, kazernes)…")
                    .desired_width((ui.available_width() - 36.0).clamp(160.0, 420.0)),
            );
            if !self.rest_zoek.is_empty() && ui.small_button("✖").clicked() {
                self.rest_zoek.clear();
            }
        });
        let q = self.rest_zoek.trim().to_lowercase();
        let toon = |trefwoorden: &str| q.is_empty() || trefwoorden.to_lowercase().contains(&q);
        let mut iets = false;

        if toon("meldingen limit voor na zoek discipline prio regio test incident builder") {
            iets = true;
            kaart(ui, "Meldingen", |ui| {
                endpoint(ui, "GET", "/api/meldingen");
                ui.label("Meldingen, nieuwste eerst. Alle parameters zijn optioneel en te combineren.");
                velden(
                    ui,
                    "api_meldingen",
                    &[
                        ("limit", "int", "aantal, standaard 200, max 1000"),
                        ("voor / na", "tijd", "ouder dan / vanaf; blader terug met voor=<tijd van de laatste>"),
                        ("zoek", "tekst", "EN/OF/NIET, ( ), \"…\"; eenheden via capcode=/discipline=/regio="),
                        ("discipline", "lijst", "komma-gescheiden: ambulance,brandweer,politie,knrm"),
                        ("prio", "lijst", "komma-gescheiden: high,medium,low"),
                        ("regio", "lijst", "komma-gescheiden regionummers 1–25, bijv. 2,11"),
                        ("test", "bool", "test=false laat testoproepen weg"),
                        ("incident", "lijst", "soortcodes, bijv. woningbrand,reanimatie,traumaheli"),
                        ("q", "builder", "filter uit de Query Builder (Exporteren → link kopiëren)"),
                    ],
                );
                self.voorbeeld(ui, basis, "/api/meldingen?regio=2&test=false&limit=20", draai, sluit, kop);
                self.voorbeeld(ui, basis, "/api/meldingen?discipline=brandweer&prio=high&zoek=gebouwbrand", draai, sluit, kop);
            });
        }

        if toon("regio veiligheidsregio nummer friesland amsterdam") {
            iets = true;
            kaart(ui, "Veiligheidsregio's (voor regio=)", |ui| {
                ui.label("Afgeleid uit de woonplaats in de tekst of uit het eenheidsnummer van de ambulance (13162 → 13).");
                let smal = ui.available_width() < 520.0;
                egui::Grid::new("api_regios")
                    .num_columns(if smal { 2 } else { 4 })
                    .striped(true)
                    .show(ui, |ui| {
                        for (i, (n, naam)) in regio::alle().enumerate() {
                            ui.label(RichText::new(n.to_string()).monospace().strong());
                            ui.label(naam);
                            if smal || i % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
            });
        }

        if toon("stats statistiek lopend incidenten bundel") {
            iets = true;
            kaart(ui, "Statistiek & lopende incidenten", |ui| {
                endpoint(ui, "GET", "/api/stats?uren=24");
                ui.label("Tellingen over de laatste `uren` (1–744): totaal, per discipline, prioriteit, uur, regio, soort en dag×uur-heatmap.");
                self.voorbeeld(ui, basis, "/api/stats?uren=24", draai, sluit, kop);

                endpoint(ui, "GET", "/api/lopend?minuten=30");
                ui.label("Lopende gebundelde incidenten (1–180 min); `groot = true` bij opschaling.");
                self.voorbeeld(ui, basis, "/api/lopend?minuten=60", draai, sluit, kop);

                endpoint(ui, "GET", "/api/melding/<id>  ·  /api/bundel/<id>");
                ui.label("Eén melding op id, of alle meldingen van één gebundeld incident (oudste eerst).");
            });
        }

        if toon("kaart helikopters masten kazernes ziekenhuizen politie redding knrm verkeer waarschuwingen osm") {
            iets = true;
            kaart(ui, "Kaartlagen & omgeving", |ui| {
                endpoint(ui, "GET", "/api/helikopters");
                ui.label("Live helikopters boven NL (ADS-B, adsb.lol, ODbL), ~20 s ververst.");
                self.voorbeeld(ui, basis, "/api/helikopters", draai, sluit, kop);
                endpoint(ui, "GET", "/api/masten");
                ui.label("Optionele opstelpunten/masten voor de kaartlaag.");
                self.voorbeeld(ui, basis, "/api/masten", draai, sluit, kop);
                endpoint(ui, "GET", "/api/kazernes · /api/ziekenhuizen · /api/politie · /api/redding");
                ui.label("OpenStreetMap (ODbL): 1.010 brandweerkazernes, 163 ziekenhuizen (75 SEH), 460 politiebureaus en 83 KNRM/reddingsstations.");
                self.voorbeeld(ui, basis, "/api/kazernes", draai, sluit, kop);
                self.voorbeeld(ui, basis, "/api/ziekenhuizen", draai, sluit, kop);
                self.voorbeeld(ui, basis, "/api/politie", draai, sluit, kop);
                self.voorbeeld(ui, basis, "/api/redding", draai, sluit, kop);
                endpoint(ui, "GET", "/api/verkeer  ·  /api/waarschuwingen");
                ui.label("Actuele files/wegwerkzaamheden (ANWB) en KNMI-weerwaarschuwingen.");
                self.voorbeeld(ui, basis, "/api/verkeer", draai, sluit, kop);
                self.voorbeeld(ui, basis, "/api/waarschuwingen", draai, sluit, kop);
            });
        }

        if toon("rss feed xml lezer") {
            iets = true;
            kaart(ui, "RSS 2.0-feed", |ui| {
                endpoint(ui, "GET", "/api/rss");
                ui.label(
                    "Zelfde filters als /api/meldingen (standaard 50 items zonder testoproepen). Extra: `titel=volledig|tekst|kort`. \
                     Items met bekende locatie bevatten een kaartafbeelding.",
                );
                self.voorbeeld(ui, basis, "/api/rss?regio=2&discipline=brandweer", draai, sluit, kop);
                self.voorbeeld(ui, basis, "/api/rss?titel=kort&limit=20", draai, sluit, kop);
            });
        }

        if toon("nodes ontvangers metrics prometheus status rssi") {
            iets = true;
            kaart(ui, "Ontvangers & Prometheus-metrics", |ui| {
                endpoint(ui, "GET", "/api/nodes");
                ui.label("Live status van de ontvangers: verbinding, aantal meldingen, RSSI (dBm), accuspanning.");
                self.voorbeeld(ui, basis, "/api/nodes", draai, sluit, kop);

                endpoint(ui, "GET", "/api/metrics");
                ui.label("Operationele cijfers in Prometheus-tekstformaat (`p2000_ingest_ok_total`, `p2000_ws_active`, wachtrijdiepte).");
                self.voorbeeld(ui, basis, "/api/metrics", draai, sluit, kop);
            });
        }

        if !iets {
            crate::stijl::lege_staat(ui, "Geen endpoints gevonden", "Wis het filter of zoek op bijv. meldingen, kaart, rss of metrics.");
        }
    }

    // --- 4. Live (WS / SSE) ---

    fn live(&mut self, ui: &mut egui::Ui, ws: &str, basis: &str, kop: &mut Option<(String, &'static str)>) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Voorbeeldtaal:").strong());
            ui.selectable_value(&mut self.taal, Taal::Cli, "CLI / curl");
            ui.selectable_value(&mut self.taal, Taal::Js, "JavaScript");
            ui.selectable_value(&mut self.taal, Taal::Python, "Python");
        });

        kaart(ui, "WebSocket — alle live events", |ui| {
            endpoint(ui, "WS", "/api/live");
            ui.label("Elke nieuwe, bijgewerkte of verwijderde melding, plus ontvangerstatus (~30 s) en helikopters (~20 s).");
            velden(
                ui,
                "api_live",
                &[
                    ("hallo", "{versie}", "eerste bericht direct na verbinden"),
                    ("melding", "{actie, melding}", "actie: nieuw · bijgewerkt · verwijderd"),
                    ("node", "{status}", "status van een ontvanger (~30 s)"),
                    ("helikopters", "{lijst}", "helikopters boven NL via ADS-B (~20 s)"),
                ],
            );
            let snippet = match self.taal {
                Taal::Cli => format!("websocat {ws}/api/live"),
                Taal::Js => format!(
                    "const ws = new WebSocket(\"{ws}/api/live\");\n\
                     ws.onmessage = (e) => {{\n  const ev = JSON.parse(e.data);\n  if (ev.type === \"melding\") console.log(ev.actie, ev.melding.tekst);\n}};"
                ),
                Taal::Python => format!(
                    "import asyncio, json, websockets\n\
                     async def main():\n  async with websockets.connect(\"{ws}/api/live\") as ws:\n    async for msg in ws:\n      ev = json.loads(msg)\n      if ev.get(\"type\") == \"melding\": print(ev[\"melding\"][\"tekst\"])\n\
                     asyncio.run(main())"
                ),
            };
            code_met_kopie(ui, &snippet, "Live-voorbeeld", kop);
        });

        kaart(ui, "Server-Sent Events (HTTP-stream)", |ui| {
            endpoint(ui, "GET", "/api/sse");
            ui.label("Zelfde events als /api/live over gewone HTTP (`text/event-stream`): werkt door elke proxy en direct met `EventSource` of `curl -N`.");
            let snippet = match self.taal {
                Taal::Cli => format!("curl -N {basis}/api/sse"),
                Taal::Js => format!(
                    "const es = new EventSource(\"{basis}/api/sse\");\n\
                     es.onmessage = (e) => {{\n  const ev = JSON.parse(e.data);\n  if (ev.type === \"melding\") console.log(ev.melding.tekst);\n}};"
                ),
                Taal::Python => format!(
                    "import urllib.request, json\n\
                     for line in urllib.request.urlopen(\"{basis}/api/sse\"):\n  if line.startswith(b\"data: \"):\n    ev = json.loads(line[6:])\n    if ev.get(\"type\") == \"melding\": print(ev[\"melding\"][\"tekst\"])"
                ),
            };
            code_met_kopie(ui, &snippet, "SSE-voorbeeld", kop);
        });

        kaart(ui, "Gefilterde live query (eigen WHERE)", |ui| {
            endpoint(ui, "WS", "/api/tabel?waar=…");
            ui.label(
                "Stuur een SurrealQL-voorwaarde mee (URL-gecodeerd). Je krijgt eerst één `rijen`-bericht (laatste 500) \
                 en daarna live elke passende `melding`. Max 32 gelijktijdige verbindingen.",
            );
            let snippet = match self.taal {
                Taal::Cli => format!("websocat \"{ws}/api/tabel?waar=discipline%20%3D%20%27brandweer%27%20AND%20prio%20%3D%20%27high%27\""),
                Taal::Js => format!(
                    "const waar = \"discipline = 'brandweer' AND prio = 'high' AND regio IN [2, 11]\";\n\
                     const ws = new WebSocket(\"{ws}/api/tabel?waar=\" + encodeURIComponent(waar));\n\
                     ws.onmessage = (e) => console.log(JSON.parse(e.data));"
                ),
                Taal::Python => format!(
                    "import asyncio, json, urllib.parse, websockets\n\
                     waar = urllib.parse.quote(\"discipline = 'brandweer' AND prio = 'high'\")\n\
                     async def main():\n  async with websockets.connect(f\"{ws}/api/tabel?waar={{waar}}\") as ws:\n    async for msg in ws: print(json.loads(msg))\n\
                     asyncio.run(main())"
                ),
            };
            code_met_kopie(ui, &snippet, "Tabel-WS-voorbeeld", kop);
        });
    }

    // --- 5. Query & Builder ---

    fn query(
        &self,
        ui: &mut egui::Ui,
        basis: &str,
        draai: &mut Option<String>,
        sluit: &mut bool,
        kop: &mut Option<(String, &'static str)>,
    ) {
        kaart(ui, "Gestructureerde Query Builder-API", |ui| {
            endpoint(ui, "GET", "/api/builder?q=…  ·  POST /api/builder");
            ui.label(
                "Query als JSON (EN/OF-groepen, kolommen, groeperen + aggregaten, sorteren, limit). Voeg `&formaat=csv` \
                 toe voor CSV-export. Bouw hem het snelst in de tab Query Builder en kopieer de link onder Exporteren.",
            );
            self.voorbeeld(
                ui,
                basis,
                "/api/builder?q=%7B%22filter%22%3A%7B%22regels%22%3A%5B%7B%22veld%22%3A%22tijd%22%2C%22op%22%3A%22laatste_uren%22%2C%22waarde%22%3A24%7D%5D%7D%2C%22groepeer%22%3A%5B%22discipline%22%5D%7D",
                draai,
                sluit,
                kop,
            );
            code_met_kopie(
                ui,
                &format!(
                    "curl -X POST {basis}/api/builder -H 'Content-Type: application/json' --data \\\n  '{{\"filter\":{{\"regels\":[{{\"veld\":\"tijd\",\"op\":\"laatste_uren\",\"waarde\":24}}]}},\n   \"groepeer\":[\"discipline\"],\"waarden\":[{{\"functie\":\"aantal\"}},{{\"functie\":\"gemiddelde\",\"veld\":\"rssi\"}}]}}'"
                ),
                "Builder-curl",
                kop,
            );
        });

        kaart(ui, "Vrije SurrealQL (alleen-lezen)", |ui| {
            endpoint(ui, "POST", "/api/query");
            ui.label(
                "Stuur SurrealQL als platte tekst in de request-body. Limieten: alleen-lezen gebruiker, max 10 s en max 2.000 rijen. \
                 Tabellen: `melding` en `node`. Tip: gebruik de tab Query Builder → ⌨ SurrealQL om interactief te testen.",
            );
            code_met_kopie(
                ui,
                &format!(
                    "curl -X POST {basis}/api/query --data \\\n  \"SELECT regio, count() AS aantal FROM melding WHERE tijd > time::now() - 1d AND test != true GROUP BY regio ORDER BY aantal DESC;\""
                ),
                "SurrealQL-curl",
                kop,
            );
            code_met_kopie(
                ui,
                "-- drukste capcodes deze week (SPLIT en GROUP BY via subquery)\n\
                 SELECT capcodes AS capcode, count() AS n FROM (\n  SELECT capcodes FROM melding WHERE regio = 2 AND tijd > time::now() - 7d SPLIT capcodes\n) GROUP BY capcode ORDER BY n DESC LIMIT 20;",
                "Capcodes-SQL",
                kop,
            );
        });
    }

    // --- 6. MCP (AI-agents) ---

    fn mcp(
        &self,
        ui: &mut egui::Ui,
        basis: &str,
        draai: &mut Option<String>,
        sluit: &mut bool,
        kop: &mut Option<(String, &'static str)>,
    ) {
        kaart(ui, "Ingebouwde MCP-server voor AI-agents", |ui| {
            endpoint(ui, "POST", "/mcp  (Streamable HTTP · JSON-RPC 2.0)");
            ui.label(
                "Koppel een AI-agent (zoals Claude Desktop, OpenCode of Cursor) rechtstreeks op P2000 zonder sleutel. \
                 Alle 7 tools zijn alleen-lezen (10 s timeout, max 2.000 rijen).",
            );
            self.voorbeeld(ui, basis, "/mcp", draai, sluit, kop);
            velden(
                ui,
                "api_mcp_tools",
                &[
                    ("zoek_meldingen", "tool", "zoeken met EN/OF/NIET, dagen/uren, discipline, prio, regio, soort, capcode"),
                    ("lopende_incidenten", "tool", "actuele gebundelde incidenten (5–180 min) incl. opschaling"),
                    ("statistiek", "tool", "tellingen per discipline, prio, uur, regio en soort (1–744 uur)"),
                    ("bundel_detail", "tool", "alle meldingen van één incident, chronologisch"),
                    ("ontvangers_status", "tool", "live verbinding, RSSI en aantal berichten per ontvanger"),
                    ("verkeer_actueel", "tool", "actuele files en wegwerkzaamheden in Nederland (ANWB)"),
                    ("surrealql_query", "tool", "vrije alleen-lezen SurrealQL-aggregaties op `melding`"),
                ],
            );
        });

        kaart(ui, "Configuratie voor MCP-clients", |ui| {
            ui.label(RichText::new("Plak in je MCP-configuratie (OpenCode, Claude Code, Cursor, …):").small().weak());
            code_met_kopie(
                ui,
                &format!(
                    "{{\n  \"mcpServers\": {{\n    \"p2000\": {{\n      \"type\": \"http\",\n      \"url\": \"{basis}/mcp\"\n    }}\n  }}\n}}"
                ),
                "MCP-config",
                kop,
            );
            ui.add_space(4.0);
            ui.label(RichText::new("Direct testen met curl (tools/list):").small().weak());
            code_met_kopie(
                ui,
                &format!(
                    "curl -s -X POST {basis}/mcp -H 'Content-Type: application/json' \\\n  -d '{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\"}}'"
                ),
                "MCP-curl",
                kop,
            );
        });
    }

    /// Eén GET-voorbeeld: de URL met "Voer uit", kopieer-URL en kopieer-curl, plus het live resultaat.
    fn voorbeeld(
        &self,
        ui: &mut egui::Ui,
        basis: &str,
        pad: &str,
        draai: &mut Option<String>,
        sluit: &mut bool,
        kop: &mut Option<(String, &'static str)>,
    ) {
        let url = format!("{basis}{pad}");
        let smal = ui.available_width() < 520.0;
        let knoppen = |ui: &mut egui::Ui, draai: &mut Option<String>, kop: &mut Option<(String, &'static str)>| {
            let bezig = self.bezig.as_ref().is_some_and(|(u, _)| u == &url);
            if bezig {
                ui.spinner();
            } else if ui
                .button(RichText::new("▶ Voer uit").color(crate::app::leesbaar(ui, Color32::from_rgb(120, 220, 140))))
                .clicked()
            {
                *draai = Some(pad.to_string());
            }
            if ui.small_button("📋").on_hover_text("URL kopiëren").clicked() {
                *kop = Some((url.clone(), "URL"));
            }
            if ui.small_button("curl").on_hover_text("curl-commando kopiëren").clicked() {
                *kop = Some((format!("curl -s '{url}'"), "curl"));
            }
        };
        egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(7.0).inner_margin(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if smal {
                ui.add(egui::Label::new(RichText::new(&url).monospace().size(12.5)).wrap());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| knoppen(ui, draai, kop));
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::Label::new(RichText::new(&url).monospace().size(12.5)).wrap());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                        if ui.small_button("curl").on_hover_text("curl-commando kopiëren").clicked() {
                            *kop = Some((format!("curl -s '{url}'"), "curl"));
                        }
                        if ui.small_button("📋").on_hover_text("URL kopiëren").clicked() {
                            *kop = Some((url.clone(), "URL"));
                        }
                        let bezig = self.bezig.as_ref().is_some_and(|(u, _)| u == &url);
                        if bezig {
                            ui.spinner();
                        } else if ui
                            .button(RichText::new("▶ Voer uit").color(crate::app::leesbaar(ui, Color32::from_rgb(120, 220, 140))))
                            .clicked()
                        {
                            *draai = Some(pad.to_string());
                        }
                    });
                });
            }
        });
        if let Some((u, r, duur)) = &self.uitkomst {
            if *u == url {
                resultaat(ui, r, *duur, sluit, kop);
            }
        }
        ui.add_space(6.0);
    }
}

fn push(ui: &mut egui::Ui, basis: &str, kop: &mut Option<(String, &'static str)>) {
    kaart(ui, "Web Push (PWA · RFC 8291)", |ui| {
        ui.label(
            "Open het 🔔-icoon bovenin om browsermeldingen in te schakelen met gebied, disciplines, prioriteit, \
             trefwoord of capcodes. Werkt via Web Push (RFC 8291) + VAPID.",
        );
        endpoint(ui, "GET", "/api/push/sleutel");
        ui.label("De publieke VAPID-sleutel (`applicationServerKey`).");
        endpoint(ui, "POST", "/api/push/aanmelden  ·  /api/push/afmelden");
        ui.label("Abonnement registreren/bijwerken met `{endpoint, p256dh, auth, regios, disciplines, prio, tekst, capcodes, opschaling}`.");
    });

    kaart(ui, "Android-app (FCM)", |ui| {
        ui.label("De native Android-app gebruikt Firebase Cloud Messaging met hetzelfde filtermodel:");
        endpoint(ui, "POST", "/api/fcm/aanmelden  ·  /api/fcm/afmelden");
        ui.label("Registreert een FCM device-token met `{token, regios, disciplines, prio, tekst, capcodes, opschaling}`.");
        ui.hyperlink_to("Android-app downloadpagina openen (/android.html)", format!("{basis}/android.html"));
    });

    kaart(ui, "Deelpagina's & kaartpreviews (OpenGraph)", |ui| {
        endpoint(ui, "GET", "/melding/<id>  ·  /incident/<id>");
        ui.label("HTML-deelpagina's met OpenGraph-preview en directe link naar de melding in de app.");
        endpoint(ui, "GET", "/melding/<id>/kaart.png  ·  /incident/<id>/kaart.png");
        ui.label("Automatisch gerenderde kaartafbeelding (PNG) voor previews in WhatsApp, Signal of RSS-lezers.");
        code_met_kopie(ui, &format!("{basis}/melding/<id>"), "Deel-URL", kop);
    });
}

// --- Bouwstenen ---

/// Een omkaderde sectie met optionele titel.
fn kaart(ui: &mut egui::Ui, titel: &str, inhoud: impl FnOnce(&mut egui::Ui)) {
    let p = crate::stijl::Palet::van(ui);
    ui.add_space(10.0);
    egui::Frame::new()
        .fill(p.vlak)
        .corner_radius(10.0)
        .inner_margin(12)
        .stroke(Stroke::new(1.0, p.rand))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !titel.is_empty() {
                ui.label(RichText::new(titel).heading().size(17.0).color(crate::app::amber(ui)));
                ui.add_space(4.0);
            }
            inhoud(ui);
        });
}

/// Gekleurde methode-badge + pad.
fn endpoint(ui: &mut egui::Ui, methode: &str, pad: &str) {
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        let kleur = match methode {
            "GET" => Color32::from_rgb(52, 168, 108),
            "POST" => Color32::from_rgb(215, 145, 50),
            "WS" => Color32::from_rgb(110, 125, 220),
            _ => Color32::from_gray(110),
        };
        egui::Frame::new().fill(kleur).corner_radius(5.0).inner_margin(egui::Margin::symmetric(7, 2)).show(ui, |ui| {
            ui.label(RichText::new(methode).strong().color(Color32::WHITE).size(11.5));
        });
        ui.label(RichText::new(pad).monospace().strong().size(14.5));
    });
}

/// Codeblok met kopieerknop + feedback.
fn code_met_kopie(ui: &mut egui::Ui, tekst: &str, label: &'static str, kop: &mut Option<(String, &'static str)>) {
    ui.add_space(4.0);
    let smal = ui.available_width() < 460.0;
    egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(6.0).inner_margin(8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        if smal {
            ui.add(egui::Label::new(RichText::new(tekst).monospace().size(12.0)).wrap());
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.small_button("📋 Kopieer").on_hover_text("kopiëren").clicked() {
                    *kop = Some((tekst.to_string(), label));
                }
            });
        } else {
            ui.horizontal_top(|ui| {
                let tekst_b = (ui.available_width() - 36.0).max(80.0);
                ui.add_sized([tekst_b, 0.0], egui::Label::new(RichText::new(tekst).monospace().size(12.5)).wrap());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    if ui.small_button("📋").on_hover_text("kopiëren").clicked() {
                        *kop = Some((tekst.to_string(), label));
                    }
                });
            });
        }
    });
}

/// Resultaat van een "Voer uit" (JSON netjes, ingekort), met kopieer- en sluitknop, of een foutmelding.
fn resultaat(
    ui: &mut egui::Ui,
    r: &Result<String, String>,
    duur_ms: Option<u64>,
    sluit: &mut bool,
    kop: &mut Option<(String, &'static str)>,
) {
    ui.add_space(4.0);
    let p = crate::stijl::Palet::van(ui);
    match r {
        Ok(body) => {
            let parsed = serde_json::from_str::<serde_json::Value>(body).ok();
            let mooi = parsed
                .as_ref()
                .and_then(|v| serde_json::to_string_pretty(v).ok())
                .unwrap_or_else(|| body.clone());
            let items = parsed.as_ref().and_then(|v| v.as_array().map(|a| format!(" · {} items", a.len()))).unwrap_or_default();
            let kb = body.len() as f32 / 1024.0;
            let duur_str = duur_ms.map(|d| format!(" · {d} ms")).unwrap_or_default();
            let n = mooi.chars().count();
            let kort: String = mooi.chars().take(6000).collect();
            let kort = if n > 6000 { format!("{kort}\n… (ingekort, {n} tekens)") } else { kort };
            egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .stroke(Stroke::new(1.0, p.rand))
                .corner_radius(6.0)
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        crate::stijl::badge(ui, "200 OK", p.groen, p.vlak2);
                        ui.label(RichText::new(format!("{kb:.1} KB{items}{duur_str}")).small().weak());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("✖").on_hover_text("sluiten").clicked() {
                                *sluit = true;
                            }
                            if ui.small_button("📋 Kopieer").on_hover_text("volledige uitvoer kopiëren").clicked() {
                                *kop = Some((mooi.clone(), "Uitvoer"));
                            }
                        });
                    });
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical().max_height(340.0).auto_shrink([false, true]).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&kort).monospace().size(12.0)).wrap());
                    });
                });
        }
        Err(e) => {
            egui::Frame::new()
                .fill(p.rood_bg)
                .stroke(Stroke::new(1.0, p.rood))
                .corner_radius(6.0)
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.colored_label(p.rood, format!("⚠ {e}"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("✖").on_hover_text("sluiten").clicked() {
                                *sluit = true;
                            }
                        });
                    });
                });
        }
    }
}

/// Tabel met drie kolommen: naam, type, uitleg (op smalle schermen gestapeld om afkappen te voorkomen).
fn velden(ui: &mut egui::Ui, id: &str, rijen: &[(&str, &str, &str)]) {
    ui.add_space(4.0);
    if ui.available_width() < 520.0 {
        for (naam, soort, uitleg) in rijen {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(*naam).monospace().strong());
                if !soort.is_empty() {
                    ui.label(RichText::new(*soort).monospace().small().weak());
                }
            });
            ui.add(egui::Label::new(RichText::new(*uitleg).small()).wrap());
            ui.add_space(3.0);
        }
        return;
    }
    egui::Grid::new(id).num_columns(3).striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
        for (naam, soort, uitleg) in rijen {
            ui.label(RichText::new(*naam).monospace().strong());
            ui.label(RichText::new(*soort).monospace().weak());
            ui.add(egui::Label::new(*uitleg).wrap());
            ui.end_row();
        }
    });
}
