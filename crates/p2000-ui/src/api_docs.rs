//! Tab "API": documentatie voor wie zelf de meldingen wil gebruiken (REST, WebSockets/SSE, eigen SurrealQL).
//! Met subsecties, gekleurde methode-badges en een "▶ Voer uit" voor de GET-voorbeelden.
//! Houd dit gelijk met `p2000_model::api` en `p2000-web` (main.rs, db.rs).

use std::sync::mpsc::Sender;

use egui::{Color32, RichText};
use p2000_model::regio;

use crate::app::Inbox;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sectie {
    Start,
    Rest,
    Live,
    Query,
    Push,
}

const SECTIES: [(Sectie, &str); 5] = [
    (Sectie::Start, "Aan de slag"),
    (Sectie::Rest, "REST"),
    (Sectie::Live, "Live (WS/SSE)"),
    (Sectie::Query, "Query (SurrealQL)"),
    (Sectie::Push, "Push"),
];

pub struct ApiDocs {
    sectie: Sectie,
    bezig: Option<String>,
    /// Laatste uitgevoerde GET: (url, resultaat-tekst of fout).
    uitkomst: Option<(String, Result<String, String>)>,
    /// Eigen pad voor de interactieve "Probeer zelf"-tester.
    eigen_pad: String,
}

impl Default for ApiDocs {
    fn default() -> Self {
        Self {
            sectie: Sectie::Start,
            bezig: None,
            uitkomst: None,
            eigen_pad: "/api/meldingen?limit=10&test=false".into(),
        }
    }
}

impl ApiDocs {
    pub fn antwoord(&mut self, url: String, r: Result<String, String>) {
        if self.bezig.as_deref() == Some(&url) {
            self.bezig = None;
        }
        self.uitkomst = Some((url, r));
    }

    fn voer_uit(&mut self, basis: &str, pad: &str, tx: &Sender<Inbox>, ctx: &egui::Context) {
        let url = format!("{basis}{pad}");
        self.bezig = Some(url.clone());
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

    pub fn ui(&mut self, ui: &mut egui::Ui, basis: &str, tx: &Sender<Inbox>) {
        let ctx = ui.ctx().clone();
        let ws = basis.replacen("http", "ws", 1);

        ui.add_space(4.0);
        ui.heading("API");
        ui.label(
            RichText::new("Open, zonder sleutel of account · JSON (UTF-8) · tijden in RFC 3339 (UTC) · alleen-lezen · CORS open")
                .weak(),
        );
        ui.add_space(6.0);
        // Subsecties op een eigen regel
        ui.horizontal_wrapped(|ui| {
            for (s, naam) in SECTIES {
                ui.selectable_value(&mut self.sectie, s, RichText::new(naam).strong());
            }
        });
        ui.separator();

        // Wat de knoppen hieronder willen uitvoeren (na de closures toegepast)
        let mut draai: Option<String> = None;
        let mut sluit_uitkomst = false;

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(920.0);
            ui.add_space(4.0);
            match self.sectie {
                Sectie::Start => self.start(ui, basis, &mut draai, &mut sluit_uitkomst),
                Sectie::Rest => self.rest(ui, basis, &mut draai, &mut sluit_uitkomst),
                Sectie::Live => live(ui, &ws, basis),
                Sectie::Query => query(ui, basis),
                Sectie::Push => push(ui, basis),
            }
            ui.add_space(24.0);
        });

        if sluit_uitkomst {
            self.uitkomst = None;
        }
        if let Some(pad) = draai {
            self.voer_uit(basis, &pad, tx, &ctx);
        }
    }

    // --- Secties ---

    fn start(&self, ui: &mut egui::Ui, basis: &str, draai: &mut Option<String>, sluit: &mut bool) {
        kaart(ui, "Snel proberen", |ui| {
            ui.label("Alles is open te gebruiken. Druk op ▶ Voer uit om een antwoord live op te halen.");
            ui.add_space(4.0);
            code(ui, basis);
            ui.add_space(4.0);
            self.voorbeeld(ui, basis, "/api/meldingen?limit=5&test=false", draai, sluit);
        });

        kaart(ui, "De melding", |ui| {
            ui.label(
                "Elk P2000-bericht wordt één melding. Komt dezelfde tekst binnen 3 minuten nog eens binnen (andere \
                 ontvanger of capcode), dan wordt die samengevoegd: `capcodes`/`nodes` groeien mee en je krijgt live een `bijgewerkt`.",
            );
            velden(
                ui,
                "api_melding",
                &[
                    ("id", "string", "unieke sleutel van de melding"),
                    ("tijd", "string", "eerste ontvangst, RFC 3339 UTC"),
                    ("tekst", "string", "de berichttekst zoals uitgezonden"),
                    ("capcodes", "[int]", "capcodes (7 cijfers, toon met voorloopnullen: 0120101)"),
                    ("eenheden", "[object]", "per bekende capcode (capcode.nl): capcode, discipline, regio, plaats, omschrijving"),
                    ("incident", "string?", "soort incident, bijv. woningbrand, reanimatie, ongeval_weg, besteld"),
                    ("ziekenhuis", "string?", "bestemming als de tekst een ziekenhuiscode bevat (LUMC, RDGG, …)"),
                    ("bundel", "string?", "incident waar de melding bij hoort; alle meldingen: GET /api/bundel/<bundel>"),
                    ("bundel_n", "int?", "aantal meldingen in die bundel"),
                    ("weer", "object?", "weer bij binnenkomst (Open-Meteo): temp, neerslag_mm, wind_kmh, windstoten_kmh, windrichting, code"),
                    ("locatie", "object?", "plek (PDOK): lat, lon, precisie (adres/postcode/weg/woonplaats), naam, woonplaats, gemeente, provincie"),
                    ("discipline", "string", "ambulance · brandweer · politie · knrm · onbekend"),
                    ("prio", "string", "high (A0/A1/P1) · medium (A2/P2) · low (B/P3) · unknown"),
                    ("regio", "int?", "veiligheidsregio 1-25, afgeleid uit plaats of eenheidsnummer"),
                    ("test", "bool", "testoproep of proefalarm (TESTOPROEP MOB e.d.)"),
                    ("plaats / postcode", "string?", "plaats en postcode uit de tekst, als aanwezig"),
                    ("soort", "string", "FLEX-berichttype: alpha, numeric, …"),
                    ("nodes / rssi / beschadigd", "", "ontvangers · beste signaalsterkte (dBm) · bitfouten gezien"),
                ],
            );
        });

        kaart(ui, "Goed om te weten", |ui| {
            for t in [
                "Discipline, prioriteit, plaats en regio zijn afgeleid uit de tekst (heuristiek) en kunnen ernaast zitten.",
                "Testoproepen (elke 5 min) staan erin met test = true; filter ze met test=false.",
                "P2000 is openbaar uitgezonden informatie; ga zorgvuldig om met berichten over personen.",
                "Wees redelijk: liever één WebSocket of /api/sse dan elke seconde pollen.",
            ] {
                ui.label(format!("• {t}"));
            }
        });
    }

    fn rest(&mut self, ui: &mut egui::Ui, basis: &str, draai: &mut Option<String>, sluit: &mut bool) {
        kaart(ui, "Probeer zelf", |ui| {
            ui.label("Voer een eigen GET-pad in en test het direct vanuit de browser.");
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(basis).monospace().weak());
                ui.add(egui::TextEdit::singleline(&mut self.eigen_pad).desired_width(360.0).hint_text("/api/meldingen?limit=10"));
                let pad = if self.eigen_pad.starts_with('/') {
                    self.eigen_pad.clone()
                } else {
                    format!("/{}", self.eigen_pad)
                };
                let url = format!("{basis}{pad}");
                let bezig = self.bezig.as_deref() == Some(url.as_str());
                if bezig {
                    ui.spinner();
                } else if ui.button(RichText::new("▶ Voer uit").color(crate::app::leesbaar(ui, Color32::from_rgb(120, 220, 140)))).clicked() {
                    *draai = Some(pad.clone());
                }
                if ui.small_button("📋 URL").on_hover_text("URL kopiëren").clicked() {
                    ui.ctx().copy_text(url.clone());
                }
                if ui.small_button("📋 curl").on_hover_text("curl-opdracht kopiëren").clicked() {
                    ui.ctx().copy_text(format!("curl -s '{url}'"));
                }
            });
            let pad = if self.eigen_pad.starts_with('/') {
                self.eigen_pad.clone()
            } else {
                format!("/{}", self.eigen_pad)
            };
            let url = format!("{basis}{pad}");
            if let Some((u, r)) = &self.uitkomst {
                if *u == url {
                    resultaat(ui, r, sluit);
                }
            }
        });

        kaart(ui, "", |ui| {
            endpoint(ui, "GET", "/api/meldingen");
            ui.label("Meldingen, nieuwste eerst. Alle parameters zijn optioneel en te combineren.");
            velden(
                ui,
                "api_meldingen",
                &[
                    ("limit", "int", "aantal, standaard 200, max 1000"),
                    ("voor / na", "tijd", "ouder dan / vanaf; samen een periode. Blader met voor=<tijd van de laatste>"),
                    ("zoek", "tekst", "alleen in de meldingtekst (hoofdletters maken niet uit); spatie/&& = en, |/||/OR = of, !/NOT = niet, ( ) groeperen, \"…\" woordgroep; eenheden via capcode=/discipline=/regio="),
                    ("discipline", "lijst", "komma-gescheiden, bijv. ambulance,brandweer"),
                    ("prio", "lijst", "komma-gescheiden, bijv. high,medium"),
                    ("regio", "lijst", "komma-gescheiden regionummers, bijv. 2,11"),
                    ("test", "bool", "test=false laat testoproepen weg"),
                    ("incident", "lijst", "komma-gescheiden soorten, bijv. woningbrand,reanimatie"),
                    ("q", "builder", "filter uit de tab Builder (Exporteren → link kopiëren); komt bovenop de andere parameters"),
                ],
            );
            self.voorbeeld(ui, basis, "/api/meldingen?regio=2&test=false&limit=20", draai, sluit);
            self.voorbeeld(ui, basis, "/api/meldingen?discipline=brandweer&prio=high&zoek=gebouwbrand", draai, sluit);
        });

        kaart(ui, "Veiligheidsregio's (voor regio=)", |ui| {
            ui.label("Afgeleid uit de woonplaats in de tekst of anders uit het eenheidsnummer van de ambulance (13162 → 13).");
            egui::Grid::new("api_regios").num_columns(4).striped(true).show(ui, |ui| {
                for (i, (n, naam)) in regio::alle().enumerate() {
                    ui.label(RichText::new(n.to_string()).monospace().strong());
                    ui.label(naam);
                    if i % 2 == 1 {
                        ui.end_row();
                    }
                }
            });
            ui.label(RichText::new(format!("Ook als link in de webapp: {basis}/#friesland of {basis}/#11")).weak());
        });

        kaart(ui, "", |ui| {
            endpoint(ui, "GET", "/api/stats?uren=24");
            ui.label("Tellingen over de laatste `uren` (1-744): totaal, per discipline, prioriteit, uur, regio, soort en dag×uur-heatmap.");
            self.voorbeeld(ui, basis, "/api/stats?uren=24", draai, sluit);
        });

        kaart(ui, "", |ui| {
            endpoint(ui, "GET", "/api/lopend?minuten=30");
            ui.label("Lopende incidenten (activiteit in de laatste `minuten`, 1-180), gegroepeerd; `groot` = opschaling.");
            self.voorbeeld(ui, basis, "/api/lopend", draai, sluit);
        });

        kaart(ui, "Kaartlagen & omgeving", |ui| {
            endpoint(ui, "GET", "/api/helikopters");
            ui.label("Helikopters boven NL (ADS-B, adsb.lol, ODbL), ~20 s ververst: traumaheli's, politie, kustwacht, …");
            self.voorbeeld(ui, basis, "/api/helikopters", draai, sluit);
            endpoint(ui, "GET", "/api/masten");
            ui.label("Bekende C2000/P2000-zendmasten voor de kaartlaag.");
            self.voorbeeld(ui, basis, "/api/masten", draai, sluit);
            endpoint(ui, "GET", "/api/kazernes  ·  /api/ziekenhuizen  ·  /api/politie  ·  /api/redding");
            ui.label("OpenStreetMap (ODbL): 1.010 brandweerkazernes, 163 ziekenhuizen (75 SEH), 460 politiebureaus en 83 KNRM/reddingsstations.");
            self.voorbeeld(ui, basis, "/api/kazernes", draai, sluit);
            self.voorbeeld(ui, basis, "/api/ziekenhuizen", draai, sluit);
            self.voorbeeld(ui, basis, "/api/politie", draai, sluit);
            self.voorbeeld(ui, basis, "/api/redding", draai, sluit);
            endpoint(ui, "GET", "/api/verkeer");
            ui.label("Actuele verkeersmeldingen / wegwerkzaamheden (kaartlaag).");
            self.voorbeeld(ui, basis, "/api/verkeer", draai, sluit);
            endpoint(ui, "GET", "/api/waarschuwingen");
            ui.label("Actuele weerwaarschuwingen voor Nederland.");
            self.voorbeeld(ui, basis, "/api/waarschuwingen", draai, sluit);
        });

        kaart(ui, "", |ui| {
            endpoint(ui, "GET", "/api/rss");
            ui.label(
                "RSS 2.0-feed voor je eigen lezer; zelfde filters als /api/meldingen. Standaard 50 items zonder testoproepen. \
                 Items met een bekende plek hebben een kaartje met de straat ingekleurd. Itemtitel via titel=: volledig \
                 (standaard: soort/prio/plaats + tekst), tekst (alleen de meldingstekst) of kort (alleen soort/prio/plaats).",
            );
            self.voorbeeld(ui, basis, "/api/rss?regio=2&discipline=brandweer", draai, sluit);
            self.voorbeeld(ui, basis, "/api/rss?zoek=mmt+uithoorn+OR+amstelveen+OR+traumaheli+ouderkerk", draai, sluit);
            self.voorbeeld(ui, basis, "/api/rss?titel=tekst", draai, sluit);
        });

        kaart(ui, "", |ui| {
            endpoint(ui, "GET", "/api/melding/<id>  ·  /api/bundel/<id>");
            ui.label(
                "Eén melding op id, of alle meldingen van één incident (bundel, oudste eerst). Ook als deelpagina \
                 /melding/<id> en /incident/<id> (HTML met OpenGraph-preview incl. kaartje).",
            );
            endpoint(ui, "GET", "/api/nodes");
            ui.label("Status van de ontvangers: verbonden decoder, aantal berichten, accuspanning, signaalsterkte.");
            self.voorbeeld(ui, basis, "/api/nodes", draai, sluit);
        });
    }

    /// Eén GET-voorbeeld: de URL met een "Voer uit"- en kopieerknop, en het resultaat eronder.
    fn voorbeeld(&self, ui: &mut egui::Ui, basis: &str, pad: &str, draai: &mut Option<String>, sluit: &mut bool) {
        let url = format!("{basis}{pad}");
        egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(6.0).inner_margin(8).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::Label::new(RichText::new(&url).monospace().size(13.0)).wrap());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    if ui.small_button("📋").on_hover_text("kopiëren").clicked() {
                        ui.ctx().copy_text(url.clone());
                    }
                    let bezig = self.bezig.as_deref() == Some(url.as_str());
                    if bezig {
                        ui.spinner();
                    } else if ui.button(RichText::new("▶ Voer uit").color(crate::app::leesbaar(ui, Color32::from_rgb(120, 220, 140)))).clicked() {
                        *draai = Some(pad.to_string());
                    }
                });
            });
        });
        if let Some((u, r)) = &self.uitkomst {
            if *u == url {
                resultaat(ui, r, sluit);
            }
        }
        ui.add_space(6.0);
    }
}

// --- Vaste secties zonder run-knop ---

fn live(ui: &mut egui::Ui, ws: &str, basis: &str) {
    kaart(ui, "", |ui| {
        endpoint(ui, "WS", "/api/live");
        ui.label("Elke nieuwe/bijgewerkte/verwijderde melding en statusupdate van een ontvanger. Filteren doe je zelf.");
        velden(
            ui,
            "api_live",
            &[
                ("hallo", "{versie}", "eerste bericht na verbinden"),
                ("melding", "{actie, melding}", "actie: nieuw · bijgewerkt · verwijderd"),
                ("node", "{status}", "status van een ontvanger, ~elke 30 s"),
                ("helikopters", "{lijst}", "helikopters boven NL (ADS-B), ~elke 20 s"),
            ],
        );
        code(ui, &format!("websocat {ws}/api/live"));
    });

    kaart(ui, "", |ui| {
        endpoint(ui, "GET", "/api/sse  (Server-Sent Events)");
        ui.label("Zelfde events als /api/live, maar als simpele HTTP-stream (text/event-stream): EventSource of `curl -N`, proxyvriendelijk.");
        code(ui, &format!("curl -N {basis}/api/sse"));
        code(
            ui,
            &format!(
                "const es = new EventSource(\"{basis}/api/sse\");\nes.onmessage = (e) => {{ const ev = JSON.parse(e.data); if (ev.type === \"melding\") console.log(ev.melding.tekst); }};"
            ),
        );
    });

    kaart(ui, "", |ui| {
        endpoint(ui, "WS", "/api/tabel?waar=…");
        ui.label(
            "Je eigen live query: een SurrealQL-voorwaarde (URL-gecodeerd). Eerst één `rijen` (laatste 500), daarna live \
             elke `melding`. Een ongeldige voorwaarde geeft één `fout` en sluit. Max 32 tegelijk open.",
        );
        code(
            ui,
            &format!(
                "// Live: brandweer P1 in Amsterdam-Amstelland en Zaanstreek-Waterland\nconst waar = \"discipline = 'brandweer' AND prio = 'high' AND regio IN [11, 13]\";\nconst ws = new WebSocket(\"{ws}/api/tabel?waar=\" + encodeURIComponent(waar));\nws.onmessage = (e) => {{ const ev = JSON.parse(e.data); /* rijen | melding | fout */ }};"
            ),
        );
    });
}

fn query(ui: &mut egui::Ui, basis: &str) {
    kaart(ui, "", |ui| {
        endpoint(ui, "GET", "/api/builder?q=…  ·  POST /api/builder");
        ui.label(
            "Query builder: een query als JSON in plaats van SurrealQL (filters in EN/OF-groepen, kolommen, groeperen met \
             aantal/som/gemiddelde/min/max, sorteren, limit). q= is base64url-JSON (of gewone, URL-gecodeerde JSON); POST stuurt \
             de JSON als body. &formaat=csv geeft CSV. Hetzelfde filter werkt met q= op /api/meldingen en /api/rss. \
             Bouw hem het makkelijkst in de tab Builder en kopieer de link onder Exporteren.",
        );
        code(
            ui,
            &format!(
                "curl -X POST {basis}/api/builder -H 'Content-Type: application/json' --data \\\n  '{{\"filter\":{{\"regels\":[{{\"veld\":\"tijd\",\"op\":\"laatste_uren\",\"waarde\":24}}]}},\n   \"groepeer\":[\"discipline\"],\"waarden\":[{{\"functie\":\"aantal\"}},{{\"functie\":\"gemiddelde\",\"veld\":\"rssi\"}}]}}'"
            ),
        );
    });
    kaart(ui, "", |ui| {
        endpoint(ui, "POST", "/api/query");
        ui.label(
            "Eigen SurrealQL als alleen-lezen gebruiker; stuur de query als platte tekst in de body. Per statement krijg \
             je {\"ok\": …} of {\"fout\": …}. Max 10 s en 2000 rijen. Tabellen: `melding` (velden als bij Aan de slag) en `node`.",
        );
        ui.label(RichText::new("Tip: gebruik de tab Query Builder (⌨ SurrealQL) in de webapp om dit meteen uit te proberen met voorbeelden.").weak());
        code(
            ui,
            &format!(
                "curl -X POST {basis}/api/query --data \\\n  \"SELECT regio, count() AS aantal FROM melding WHERE tijd > time::now() - 1d AND test != true GROUP BY regio ORDER BY aantal DESC;\""
            ),
        );
        code(
            ui,
            "-- meest gebruikte capcodes in Friesland deze week (SPLIT en GROUP BY niet samen: subquery)\nSELECT capcodes AS capcode, count() AS n FROM (SELECT capcodes FROM melding WHERE regio = 2 AND tijd > time::now() - 7d SPLIT capcodes)\n  GROUP BY capcode ORDER BY n DESC LIMIT 20;\n-- brandweer met hoge prioriteit per plaats\nSELECT plaats, count() AS n FROM melding WHERE discipline = 'brandweer' AND prio = 'high' GROUP BY plaats;",
        );
    });
}

fn push(ui: &mut egui::Ui, basis: &str) {
    kaart(ui, "Push-notificaties (PWA)", |ui| {
        ui.label(
            "De app is te installeren (PWA) en kan meldingen op je telefoon sturen, ook als ze dicht is — kies gebied, \
             disciplines en prioriteit met de 🔔-knop. Techniek: Web Push (RFC 8291) + VAPID.",
        );
        endpoint(ui, "GET", "/api/push/sleutel");
        ui.label("De publieke VAPID-sleutel (applicationServerKey).");
        endpoint(ui, "POST", "/api/push/aanmelden · /api/push/afmelden");
        ui.label("Abonnement beheren: aanmelden met {subscription + filter (regios, disciplines, prio)}, afmelden met {endpoint}.");
        ui.label(RichText::new(format!("Deelbare pagina's met preview: {basis}/melding/<id> en {basis}/incident/<id>")).weak());
    });
}

// --- Bouwstenen ---

/// Een omkaderde sectie met optionele titel.
fn kaart(ui: &mut egui::Ui, titel: &str, inhoud: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(10.0);
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(10.0)
        .inner_margin(12)
        .stroke(egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !titel.is_empty() {
                ui.label(RichText::new(titel).heading().size(18.0).color(crate::app::amber(ui)));
                ui.add_space(4.0);
            }
            inhoud(ui);
        });
}

/// Gekleurde methode-badge + pad.
fn endpoint(ui: &mut egui::Ui, methode: &str, pad: &str) {
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let kleur = match methode {
            "GET" => Color32::from_rgb(60, 160, 90),
            "POST" => Color32::from_rgb(200, 140, 60),
            "WS" => Color32::from_rgb(120, 120, 210),
            _ => Color32::from_gray(110),
        };
        egui::Frame::new().fill(kleur).corner_radius(5.0).inner_margin(egui::Margin::symmetric(7, 2)).show(ui, |ui| {
            ui.label(RichText::new(methode).strong().color(Color32::WHITE).size(12.0));
        });
        ui.label(RichText::new(pad).monospace().strong().size(15.0));
    });
}

/// Codeblok met kopieerknop.
fn code(ui: &mut egui::Ui, tekst: &str) {
    egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(4.0).inner_margin(8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            ui.add(egui::Label::new(RichText::new(tekst).monospace()).wrap());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                if ui.small_button("📋").on_hover_text("kopiëren").clicked() {
                    ui.ctx().copy_text(tekst.to_string());
                }
            });
        });
    });
}

/// Resultaat van een "Voer uit" (JSON netjes, ingekort), met kopieer- en sluitknop, of een foutmelding.
fn resultaat(ui: &mut egui::Ui, r: &Result<String, String>, sluit: &mut bool) {
    ui.add_space(4.0);
    match r {
        Ok(body) => {
            let mooi = serde_json::from_str::<serde_json::Value>(body)
                .ok()
                .and_then(|v| serde_json::to_string_pretty(&v).ok())
                .unwrap_or_else(|| body.clone());
            let n = mooi.chars().count();
            let kort: String = mooi.chars().take(6000).collect();
            let kort = if n > 6000 { format!("{kort}\n… (ingekort, {n} tekens)") } else { kort };
            egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(4.0).inner_margin(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{n} tekens")).small().weak());
                    if ui.small_button("📋 JSON").on_hover_text("volledige JSON kopiëren").clicked() {
                        ui.ctx().copy_text(mooi.clone());
                    }
                    if ui.small_button("✖").on_hover_text("sluiten").clicked() {
                        *sluit = true;
                    }
                });
                egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(&kort).monospace().size(12.0)).wrap());
                });
            });
        }
        Err(e) => {
            ui.horizontal(|ui| {
                ui.colored_label(ui.visuals().error_fg_color, format!("⚠ {e}"));
                if ui.small_button("✖").on_hover_text("sluiten").clicked() {
                    *sluit = true;
                }
            });
        }
    }
}

/// Tabel met drie kolommen: naam, type, uitleg.
fn velden(ui: &mut egui::Ui, id: &str, rijen: &[(&str, &str, &str)]) {
    ui.add_space(4.0);
    egui::Grid::new(id).num_columns(3).striped(true).spacing([12.0, 4.0]).show(ui, |ui| {
        for (naam, soort, uitleg) in rijen {
            ui.label(RichText::new(*naam).monospace().strong());
            ui.label(RichText::new(*soort).monospace().weak());
            ui.add(egui::Label::new(*uitleg).wrap());
            ui.end_row();
        }
    });
}
