//! Huisstijl en herbruikbare UI-bouwstenen voor P2000, geïnspireerd op de SkirmTAK-UI (`fastframe`-stijl),
//! maar in zuivere `egui 0.37` zodat de frontend klein en zonder versieconflicten blijft.
//!
//! Drie standen: **meldkamer-donker** (leisteen met amber accent `#f2a541`), **daglicht** (scherp en helder)
//! en **zachtgrijs**. De disciplinekleuren (geel/rood/blauw) blijven voor ambulance, brandweer en politie.

use egui::{Color32, CornerRadius, Margin, RichText, Stroke, Vec2};
use serde::{Deserialize, Serialize};

/// Kleurstand van de app (onthouden in browser/opslag).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemaModus {
    #[default]
    Systeem,
    Donker,
    Licht,
    Zachtgrijs,
}

impl ThemaModus {
    pub fn naar_egui(self) -> egui::ThemePreference {
        match self {
            ThemaModus::Systeem => egui::ThemePreference::System,
            ThemaModus::Donker | ThemaModus::Zachtgrijs => egui::ThemePreference::Dark,
            ThemaModus::Licht => egui::ThemePreference::Light,
        }
    }
}

/// Actief kleurenpalet voor eigen frames, kaarten en navigatie.
#[derive(Clone, Copy, Debug)]
pub struct Palet {
    pub donker: bool,
    pub achtergrond: Color32,
    pub chrome: Color32,
    pub vlak: Color32,
    pub vlak2: Color32,
    pub rand: Color32,
    pub tekst: Color32,
    pub zacht: Color32,
    pub accent: Color32,
    pub accent_bg: Color32,
    pub groen: Color32,
    pub rood: Color32,
    pub rood_bg: Color32,
    pub geel: Color32,
}

impl Palet {
    pub fn donker() -> Self {
        // Omnia-geïnspireerd diep nachtblauw met warm goud accent en subtiele glasranden.
        Self {
            donker: true,
            achtergrond: Color32::from_rgb(0x0c, 0x12, 0x22),
            chrome: Color32::from_rgb(0x12, 0x1a, 0x2e),
            vlak: Color32::from_rgb(0x15, 0x1e, 0x35),
            vlak2: Color32::from_rgb(0x1d, 0x28, 0x45),
            rand: Color32::from_rgba_unmultiplied(255, 255, 255, 24),
            tekst: Color32::from_rgb(0xec, 0xef, 0xf6),
            zacht: Color32::from_rgb(0x9e, 0xa8, 0xc2),
            accent: Color32::from_rgb(0xf5, 0xb8, 0x4a),
            accent_bg: Color32::from_rgb(0x3a, 0x2f, 0x1a),
            groen: Color32::from_rgb(0x34, 0xd3, 0x99),
            rood: Color32::from_rgb(0xfb, 0x71, 0x85),
            rood_bg: Color32::from_rgb(0x45, 0x1e, 0x2a),
            geel: Color32::from_rgb(0xfc, 0xd3, 0x4d),
        }
    }

    pub fn zachtgrijs() -> Self {
        // Valentia-geïnspireerd koel leiblauw met cyaan interactie-accent.
        Self {
            donker: true,
            achtergrond: Color32::from_rgb(0x19, 0x20, 0x30),
            chrome: Color32::from_rgb(0x1f, 0x27, 0x3a),
            vlak: Color32::from_rgb(0x25, 0x2e, 0x44),
            vlak2: Color32::from_rgb(0x2e, 0x39, 0x52),
            rand: Color32::from_rgba_unmultiplied(255, 255, 255, 28),
            tekst: Color32::from_rgb(0xe8, 0xec, 0xf6),
            zacht: Color32::from_rgb(0x9a, 0xa5, 0xc0),
            accent: Color32::from_rgb(0x22, 0xd3, 0xee),
            accent_bg: Color32::from_rgb(0x16, 0x38, 0x48),
            groen: Color32::from_rgb(0x34, 0xd3, 0x99),
            rood: Color32::from_rgb(0xfb, 0x71, 0x85),
            rood_bg: Color32::from_rgb(0x44, 0x22, 0x2e),
            geel: Color32::from_rgb(0xfb, 0xbf, 0x24),
        }
    }

    pub fn licht() -> Self {
        // Omnia-geïnspireerd warm papierlicht met spierwitte kaarten en rustige warme randen.
        Self {
            donker: false,
            achtergrond: Color32::from_rgb(0xf6, 0xf3, 0xec),
            chrome: Color32::from_rgb(0xef, 0xeb, 0xe2),
            vlak: Color32::WHITE,
            vlak2: Color32::from_rgb(0xe9, 0xe4, 0xd9),
            rand: Color32::from_rgba_unmultiplied(40, 30, 10, 30),
            tekst: Color32::from_rgb(0x1b, 0x1e, 0x26),
            zacht: Color32::from_rgb(0x5f, 0x62, 0x6c),
            accent: Color32::from_rgb(0xb8, 0x6b, 0x00),
            accent_bg: Color32::from_rgb(0xfa, 0xeb, 0xce),
            groen: Color32::from_rgb(0x0f, 0x8a, 0x5c),
            rood: Color32::from_rgb(0xc9, 0x32, 0x46),
            rood_bg: Color32::from_rgb(0xfc, 0xe4, 0xe7),
            geel: Color32::from_rgb(0xb5, 0x7e, 0x00),
        }
    }

    pub fn van(ui: &egui::Ui) -> Self {
        Self::van_ctx(ui.ctx())
    }

    pub fn van_ctx(ctx: &egui::Context) -> Self {
        let modus = ctx.data(|d| d.get_temp::<ThemaModus>(egui::Id::unique("p2000-thema-modus"))).unwrap_or_default();
        match modus {
            ThemaModus::Zachtgrijs => Self::zachtgrijs(),
            ThemaModus::Licht => Self::licht(),
            ThemaModus::Donker => Self::donker(),
            ThemaModus::Systeem => {
                if ctx.theme() == egui::Theme::Dark { Self::donker() } else { Self::licht() }
            }
        }
    }
}

/// Past het palet toe op zowel de donkere als de lichte egui-stijl.
pub fn pas_thema_toe(ctx: &egui::Context, modus: ThemaModus) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("p2000-thema-modus"), modus));
    let donker_p = if modus == ThemaModus::Zachtgrijs { Palet::zachtgrijs() } else { Palet::donker() };
    let licht_p = Palet::licht();
    for (thema, p) in [(egui::Theme::Dark, donker_p), (egui::Theme::Light, licht_p)] {
        ctx.style_mut_of(thema, |s| {
            let v = &mut s.visuals;
            v.panel_fill = p.chrome;
            v.window_fill = p.vlak;
            v.faint_bg_color = p.vlak2;
            v.extreme_bg_color = p.achtergrond;
            v.weak_text_color = Some(p.zacht);
            v.hyperlink_color = p.accent;
            v.selection.bg_fill = p.accent_bg;
            v.selection.stroke = Stroke::new(1.0, p.accent);
            v.window_stroke = Stroke::new(1.0, p.rand);
            v.window_corner_radius = CornerRadius::same(12);
            v.window_shadow = schaduw(p.donker);
            v.widgets.noninteractive.bg_fill = p.vlak;
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.rand);
            v.widgets.noninteractive.fg_stroke.color = p.tekst;
            v.widgets.inactive.bg_fill = p.vlak2;
            v.widgets.inactive.weak_bg_fill = p.vlak2;
            v.widgets.inactive.bg_stroke = Stroke::new(1.0, p.rand);
            v.widgets.inactive.fg_stroke.color = p.tekst;
            v.widgets.inactive.corner_radius = CornerRadius::same(6);
            v.widgets.hovered.bg_fill = p.vlak2.lerp_to_gamma(p.accent, 0.14);
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent);
            v.widgets.hovered.fg_stroke.color = p.tekst;
            v.widgets.hovered.corner_radius = CornerRadius::same(6);
            v.widgets.active.bg_fill = p.accent_bg;
            v.widgets.active.bg_stroke = Stroke::new(1.0, p.accent);
            v.widgets.active.fg_stroke.color = p.tekst;
            v.widgets.active.corner_radius = CornerRadius::same(6);
            s.spacing.button_padding = egui::vec2(8.0, 4.0);
            s.spacing.item_spacing = egui::vec2(6.0, 5.0);
        });
    }
    ctx.set_theme(modus.naar_egui());
}

/// Zachte slagschaduw voor zwevende panelen (geïnspireerd op Omnia/Valentia).
pub fn schaduw(donker: bool) -> egui::Shadow {
    egui::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(if donker { 110 } else { 38 }),
    }
}

/// Smal scherm (telefoon): compacte navigatie.
pub fn smal(ctx: &egui::Context) -> bool {
    ctx.content_rect().width() < 640.0
}

/// Leesbare voorgrondkleur (donker of wit) op een gegeven achtergrondkleur.
pub fn leesbaar_op(bg: Color32) -> Color32 {
    let lum = 0.299 * bg.r() as f32 + 0.587 * bg.g() as f32 + 0.114 * bg.b() as f32;
    if lum > 155.0 { Color32::from_rgb(0x14, 0x18, 0x1d) } else { Color32::WHITE }
}

/// Kleine ronde statusstip.
pub fn stip(ui: &mut egui::Ui, kleur: Color32, straal: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(straal * 2.0 + 4.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), straal, kleur);
    resp
}

/// Pill-badge met eigen voor- en achtergrondkleur.
pub fn badge(ui: &mut egui::Ui, tekst: &str, kleur: Color32, achtergrond: Color32) -> egui::Response {
    egui::Frame::new()
        .fill(achtergrond)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(tekst).size(11.0).strong().color(kleur));
        })
        .response
}

/// Kopje van een navigatiegroep (kleine hoofdletters, zacht).
pub fn sectie_kop(ui: &mut egui::Ui, tekst: &str) {
    let p = Palet::van(ui);
    ui.add_space(8.0);
    ui.label(RichText::new(tekst.to_uppercase()).size(10.5).strong().color(p.zacht));
    ui.add_space(2.0);
}

/// Consistente paginakop met optionele subtitel.
pub fn pagina_kop(ui: &mut egui::Ui, titel: &str, sub: Option<&str>) {
    let p = Palet::van(ui);
    ui.label(RichText::new(titel).size(18.0).strong().color(p.tekst));
    if let Some(s) = sub {
        ui.label(RichText::new(s).small().color(p.zacht));
    }
}

/// KPI-kaart voor overzichten (Statistiek, Nu bezig).
pub fn kpi_kaart(ui: &mut egui::Ui, label: &str, waarde: &str, kleur: Color32, sub: Option<&str>) {
    let p = Palet::van(ui);
    egui::Frame::new()
        .fill(p.vlak)
        .stroke(Stroke::new(1.0, p.rand))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(116.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(label.to_uppercase()).size(10.0).strong().color(p.zacht));
                ui.label(RichText::new(waarde).size(20.0).strong().color(kleur));
                if let Some(s) = sub {
                    ui.label(RichText::new(s).size(10.5).color(p.zacht));
                }
            });
        });
}

/// Responsieve rij KPI-kaarten: op smalle schermen in 2 kolommen (zonder afkappen), op brede schermen naast elkaar.
pub fn kpi_rij(ui: &mut egui::Ui, id: &str, kaarten: &[(&str, String, Color32, Option<String>)]) {
    let breedte = ui.available_width();
    let kolommen = if breedte < 460.0 { 2 } else { kaarten.len().max(1) };
    let kaart_b = ((breedte - (kolommen.saturating_sub(1) as f32) * 8.0) / kolommen as f32).max(116.0);
    let p = Palet::van(ui);
    egui::Grid::new(id).num_columns(kolommen).spacing([8.0, 8.0]).show(ui, |ui| {
        for (i, (label, waarde, kleur, sub)) in kaarten.iter().enumerate() {
            egui::Frame::new()
                .fill(p.vlak)
                .stroke(Stroke::new(1.0, p.rand))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width((kaart_b - 22.0).max(96.0));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(label.to_uppercase()).size(10.0).strong().color(p.zacht));
                        ui.label(RichText::new(waarde).size(20.0).strong().color(*kleur));
                        if let Some(s) = sub {
                            ui.label(RichText::new(s).size(10.5).color(p.zacht));
                        }
                    });
                });
            if (i + 1) % kolommen == 0 {
                ui.end_row();
            }
        }
    });
}

/// Rustige lege staat als een filter of overzicht niets oplevert.
pub fn lege_staat(ui: &mut egui::Ui, titel: &str, uitleg: &str) {
    let p = Palet::van(ui);
    egui::Frame::new()
        .fill(p.vlak)
        .stroke(Stroke::new(1.0, p.rand))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(18, 16))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(titel).size(14.5).strong().color(p.tekst));
                ui.add_space(4.0);
                ui.label(RichText::new(uitleg).small().color(p.zacht));
            });
        });
}

/// Korte melding rechtsonder (vervangt de losse `deel-toast` Area).
#[derive(Clone, Debug)]
pub struct Toast {
    pub tekst: String,
    pub start: f64,
    pub duur_s: f64,
    pub fout: bool,
}

impl Toast {
    pub fn info(tekst: impl Into<String>, nu: f64) -> Self {
        Self { tekst: tekst.into(), start: nu, duur_s: 3.5, fout: false }
    }
}

/// Strakke mobiele modal-sheet met gedimde achtergrond, afgeronde bovenkant en sluitknop.
/// Tikt op de achtergrond of op `Sluiten` → zet `*open = false`.
pub fn mobiel_sheet(
    ctx: &egui::Context,
    id: &str,
    titel: &str,
    open: &mut bool,
    top_min: f32,
    onder_max: f32,
    inhoud: impl FnOnce(&mut egui::Ui),
) {
    if !*open {
        return;
    }
    let scherm = ctx.content_rect();
    let p = Palet::van_ctx(ctx);
    let mut sluiten = false;

    // Gedimde achtergrond over het hoofdscherm (tussen kopbalk en onderbalk, zodat de kopbalk klikbaar blijft)
    let dek_rect = egui::Rect::from_min_max(egui::pos2(scherm.left(), top_min), egui::pos2(scherm.right(), onder_max));
    egui::Area::new(egui::Id::unique((id, "backdrop")))
        .fixed_pos(dek_rect.min)
        .order(egui::Order::Middle)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(dek_rect.size(), egui::Sense::click());
            ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(if p.donker { 145 } else { 95 }));
            if resp.clicked() {
                sluiten = true;
            }
        });

    let breedte = (scherm.width() - 16.0).max(260.0);
    let max_h = (onder_max - top_min - 12.0).max(220.0);
    egui::Area::new(egui::Id::unique(id))
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -(scherm.bottom() - onder_max + 6.0)))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(p.vlak)
                .stroke(Stroke::new(1.0, p.rand))
                .corner_radius(CornerRadius::same(14))
                .shadow(schaduw(p.donker))
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(breedte - 28.0);
                    ui.set_max_height(max_h - 24.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(titel).size(16.0).strong().color(p.tekst));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(egui::Button::new("Sluiten").min_size(egui::vec2(64.0, 28.0))).clicked() {
                                sluiten = true;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt((id, "scroll"))
                        .max_height((max_h - 76.0).max(140.0))
                        .auto_shrink([false, true])
                        .show(ui, inhoud);
                });
        });

    if sluiten {
        *open = false;
    }
}

/// Tekent actieve toasts en ruimt verlopen meldingen op.
pub fn toon_toasts(ctx: &egui::Context, toasts: &mut Vec<Toast>) {
    if toasts.is_empty() {
        return;
    }
    let nu = ctx.input(|i| i.time);
    toasts.retain(|t| nu - t.start < t.duur_s);
    if toasts.is_empty() {
        return;
    }
    let p = Palet::van_ctx(ctx);
    let y_offset = if smal(ctx) {
        if cfg!(target_os = "android") { -104.0 } else { -84.0 }
    } else {
        -32.0
    };
    egui::Area::new(egui::Id::unique("p2000-toasts"))
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, y_offset))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                for t in toasts.iter().rev().take(3) {
                    let (bg, rand, fg) = if t.fout {
                        (p.rood_bg, p.rood, p.rood)
                    } else {
                        (p.vlak, p.accent, p.tekst)
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(Stroke::new(1.0, rand))
                        .corner_radius(CornerRadius::same(10))
                        .shadow(schaduw(p.donker))
                        .inner_margin(Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&t.tekst).strong().color(fg));
                        });
                    ui.add_space(4.0);
                }
            });
        });
    // Zonder continu 60 fps: elke 250 ms kijken volstaat om een toast op tijd weg te halen
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leesbaarheid_klopt() {
        assert_eq!(leesbaar_op(Color32::from_rgb(240, 210, 40)), Color32::from_rgb(0x14, 0x18, 0x1d));
        assert_eq!(leesbaar_op(Color32::from_rgb(20, 30, 50)), Color32::WHITE);
    }
}
