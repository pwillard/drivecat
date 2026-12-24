//! Text sizes and colours, readable in both the light and the dark theme (the window
//! follows the Windows app theme).
use eframe::egui::{self, Color32, FontId, TextStyle};

pub fn apply(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, FontId::proportional(19.0)),
            (TextStyle::Body, FontId::proportional(14.5)),
            (TextStyle::Button, FontId::proportional(14.5)),
            (TextStyle::Monospace, FontId::monospace(13.5)),
            (TextStyle::Small, FontId::proportional(12.5)),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 5.0);
        s.spacing.button_padding = egui::vec2(8.0, 3.0);
        s.visuals.disabled_alpha = 0.6;
        // Table rows are clicked, not text-selected.
        s.interaction.selectable_labels = false;
    });
    ctx.style_mut_of(egui::Theme::Dark, |s| {
        s.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(210);
        s.visuals.weak_text_color = Some(Color32::from_gray(160));
    });
    ctx.style_mut_of(egui::Theme::Light, |s| {
        s.visuals.weak_text_color = Some(Color32::from_gray(90));
    });
}

pub fn good(v: &egui::Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgb(110, 220, 130)
    } else {
        Color32::from_rgb(20, 120, 45)
    }
}

pub fn bad(v: &egui::Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgb(255, 140, 130)
    } else {
        Color32::from_rgb(180, 30, 30)
    }
}

/// Folder names.
pub fn folder(v: &egui::Visuals) -> Color32 {
    if v.dark_mode {
        Color32::from_rgb(245, 200, 100)
    } else {
        Color32::from_rgb(130, 80, 0)
    }
}
