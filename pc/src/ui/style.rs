use eframe::egui::*;

pub const BG: Color32 = Color32::from_rgb(22, 27, 38);
pub const SIDE: Color32 = Color32::from_rgb(17, 21, 30);
pub const CARD: Color32 = Color32::from_rgb(32, 39, 54);
pub const RAISED: Color32 = Color32::from_rgb(44, 53, 72);
pub const LINE: Color32 = Color32::from_rgb(52, 62, 82);
pub const INK: Color32 = Color32::from_rgb(244, 239, 230);
pub const DIM: Color32 = Color32::from_rgb(163, 173, 192);
pub const HOT: Color32 = Color32::from_rgb(255, 138, 76);
pub const ON_HOT: Color32 = Color32::from_rgb(34, 19, 10);
pub const GOOD: Color32 = Color32::from_rgb(111, 207, 151);
pub const BAD: Color32 = Color32::from_rgb(242, 122, 122);

pub fn apply(ctx: &Context) {
    let mut f = FontDefinitions::default();
    let dir = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap_or("C:\\Windows".into())).join("Fonts");
    let mut add = |name: &str, file: &str| {
        let Ok(b) = std::fs::read(dir.join(file)) else { return false };
        f.font_data.insert(name.into(), FontData::from_owned(b).into());
        true
    };
    let (ui, bold, sym) = (add("ui", "segoeui.ttf"), add("bold", "seguisb.ttf"), add("sym", "seguisym.ttf"));
    let base = f.families.get_mut(&FontFamily::Proportional).unwrap();
    if sym {
        base.insert(0, "sym".into());
    }
    if ui {
        base.insert(0, "ui".into());
    }
    let mut strong = base.clone();
    if bold {
        strong.insert(0, "bold".into());
    }
    f.families.insert(FontFamily::Name("bold".into()), strong);
    ctx.set_fonts(f);
    ctx.set_theme(Theme::Dark);
    ctx.style_mut_of(Theme::Dark, |s| {
        s.text_styles = [
            (TextStyle::Heading, FontId::new(22.0, FontFamily::Name("bold".into()))),
            (TextStyle::Body, FontId::proportional(14.5)),
            (TextStyle::Button, FontId::proportional(14.5)),
            (TextStyle::Small, FontId::proportional(12.5)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(14.0, 8.0);
        s.spacing.interact_size.y = 34.0;
        s.spacing.scroll = style::ScrollStyle::thin();
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.extreme_bg_color = SIDE;
        v.override_text_color = Some(INK);
        v.hyperlink_color = HOT;
        v.selection.bg_fill = HOT.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0_f32, HOT);
        v.window_stroke = Stroke::new(1.0_f32, LINE);
        v.window_corner_radius = CornerRadius::same(14);
        for (w, fill) in [(&mut v.widgets.inactive, CARD), (&mut v.widgets.hovered, RAISED), (&mut v.widgets.active, LINE), (&mut v.widgets.open, RAISED)] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::new(1.0_f32, LINE);
            w.fg_stroke = Stroke::new(1.0_f32, INK);
            w.corner_radius = CornerRadius::same(9);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    });
}

pub fn bold(s: impl Into<String>) -> RichText {
    RichText::new(s).family(FontFamily::Name("bold".into()))
}
pub fn dim(s: impl Into<String>) -> RichText {
    RichText::new(s).color(DIM)
}
pub fn small(s: impl Into<String>) -> RichText {
    RichText::new(s).color(DIM).small()
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new().fill(CARD).corner_radius(12).inner_margin(Margin::same(14)).show(ui, add).inner
}

pub fn primary(ui: &mut Ui, text: &str) -> Response {
    ui.add(Button::new(bold(text).color(ON_HOT)).fill(HOT).stroke(Stroke::NONE))
}

pub fn slim(ui: &mut Ui, text: &str) -> Response {
    ui.scope(|ui| {
        ui.spacing_mut().button_padding = vec2(10.0, 4.0);
        ui.add(Button::new(dim(text).size(13.0)).min_size(vec2(0.0, 28.0)))
    })
    .inner
}

pub fn empty(ui: &mut Ui, title: &str, body: &str) {
    ui.add_space((ui.available_height() * 0.3).min(160.0));
    ui.vertical_centered(|ui| {
        ui.label(bold(title).size(17.0));
        ui.set_max_width(400.0);
        ui.label(dim(body));
    });
}

/// Two rings and a moon, lit when the device is linked.
pub fn orb(ui: &mut Ui, size: f32, on: bool) {
    let (r, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    let (p, c) = (ui.painter(), r.center());
    let k = size / 34.0;
    p.circle_stroke(c, 14.0 * k, Stroke::new(1.6 * k, if on { HOT } else { LINE }));
    p.circle_filled(c, 6.0 * k, if on { INK } else { DIM.gamma_multiply(0.6) });
    if on {
        p.circle_filled(c + vec2(12.1, -7.0) * k, 3.6 * k, HOT);
    }
}

pub fn ago(ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let Some(t) = Local.timestamp_millis_opt(ms).single().filter(|_| ms > 0) else { return String::new() };
    let now = Local::now();
    let days = (now.date_naive() - t.date_naive()).num_days();
    match days {
        0 => t.format("%-I:%M %p").to_string(),
        1 => "Yesterday".into(),
        2..=6 => t.format("%A").to_string(),
        _ => t.format("%b %-d").to_string(),
    }
}

pub fn bytes(n: u64) -> String {
    match n {
        0..=999_999 => format!("{} KB", n.div_ceil(1000)),
        1_000_000..=999_999_999 => format!("{:.1} MB", n as f64 / 1e6),
        _ => format!("{:.1} GB", n as f64 / 1e9),
    }
}
