//! gitux's look: dense, square and flat. Hairline rules split panes, rows are 22 points tall,
//! selection is a tint with a 2 point accent bar on its left edge, and nothing is rounded
//! beyond a 2 point corner on chips and buttons.

use rune::tok::{self, TextStyle};
use rune::{Color, El, oklch};
use rune_kit::{BySize, ButtonMetrics, IconButton, SegmentedMetrics, IconButtonMetrics, IconButtonVariant, Kit, Radius};

/// Inside the islands: the sidebar, history, file lists and diffs. Darker than the frame
/// around them, so the content sits recessed in it.
pub fn bg() -> Color {
    oklch(0.145, 0.0, 0.0)
}
/// The window frame behind the islands: the tab bar, toolbar and the gaps between islands.
pub fn well() -> Color {
    oklch(0.20, 0.0, 0.0)
}
/// A step up from the islands: the commit box, the active tab, popovers.
pub fn panel() -> Color {
    oklch(0.165, 0.0, 0.0)
}
/// Fields, hovers and pressed buttons, on the frame or in an island.
pub fn raised() -> Color {
    oklch(0.26, 0.0, 0.0)
}
/// A hovered row on a menu or popover: a clear step above their lighter surface.
pub fn menu_hover() -> Color {
    oklch(0.30, 0.0, 0.0)
}
/// One-pixel rules between panes and under headers.
pub fn line() -> Color {
    oklch(0.31, 0.0, 0.0)
}
/// A dialog's surface: a step above everything behind the scrim, so the dialog stands off
/// the window, and its fields (on `bg`) sit in it as wells.
pub fn surface() -> Color {
    oklch(0.20, 0.0, 0.0)
}
/// A text field's well in an island: a tonal step up from the island, with no outline.
pub fn field() -> Color {
    oklch(0.19, 0.0, 0.0)
}
/// The edge a field shows while it's being typed in.
pub fn focus_edge() -> Color {
    accent().alpha(0.45)
}
/// Corner radius for fields, chips, buttons and other controls.
pub const CONTROL_R: f32 = 5.0;

/// A text field's box in an island: a soft tonal well, rounded, with no outline at rest and a
/// quiet accent edge while focused. (Dialog fields sit darker than their surface instead.)
pub fn field_box(e: El, focused: bool) -> El {
    e.radius(CONTROL_R).fill(field()).border(1.0, if focused { focus_edge() } else { Color::TRANSPARENT })
}

/// A field's or card's edge on a dialog: firmer than `line`, which nearly vanishes there.
pub fn edge() -> Color {
    oklch(0.29, 0.0, 0.0)
}
pub fn text() -> Color {
    oklch(0.96, 0.0, 0.0)
}
pub fn dim() -> Color {
    oklch(0.77, 0.0, 0.0)
}
pub fn faint() -> Color {
    oklch(0.61, 0.0, 0.0)
}
pub fn accent() -> Color {
    oklch(0.90, 0.0, 0.0)
}
/// A hue for `seed` from outside the blue band (170°–290°), for avatars, tab dots and such.
pub fn hue(seed: &str) -> f32 {
    let h = seed.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32) % 240;
    (if h >= 170 { h + 120 } else { h }) as f32
}
pub fn danger() -> Color {
    oklch(0.66, 0.19, 25.0)
}

// The grid. Everything sits on 4pt steps; text in every pane starts `GUTTER` in from its left
// edge, and a row's trailing icon button ends `EDGE` in from its right, so labels and buttons
// line up from the sidebar to the commit box.

/// Every list row: commits, files, refs.
pub const ROW_H: f32 = 24.0;
/// Header strips over lists and panes.
pub const STRIP_H: f32 = 28.0;
/// The toolbar and the sidebar's title, so their bottom rules meet.
pub const BAR_H: f32 = 36.0;
/// Where text starts in from a pane's left edge.
pub const GUTTER: f32 = 12.0;
/// How far a row's trailing button sits in from the right edge.
pub const EDGE: f32 = 6.0;
/// Icon size beside text, and the gap after it.
pub const ICON: f32 = 16.0;
pub const ICON_GAP: f32 = 6.0;
/// Where a label that follows an icon starts: rows without an icon indent to the same line.
pub const INDENT: f32 = GUTTER + ICON + ICON_GAP;

pub const BODY: TextStyle = TextStyle::new(12.0, 400.0);
pub const STRONG: TextStyle = TextStyle::new(12.0, 600.0);
pub const SMALL: TextStyle = TextStyle::new(11.0, 500.0);
/// Section and column headings, in capitals.
pub const MONO: TextStyle = TextStyle::new(11.5, 400.0).mono();
pub const MONO_SMALL: TextStyle = TextStyle::new(10.5, 500.0).mono();

/// The `tok::Theme` the rest of the views take, in this palette.
pub fn theme() -> tok::Theme {
    tok::Theme {
        bg: bg(),
        card: panel(),
        card_border: line(),
        text: text(),
        text_secondary: dim(),
        separator: line(),
        hover: Color::WHITE.alpha(0.025),
        ..tok::theme(true)
    }
}

/// rune-kit's neutral kit, squared off and flattened, with compact buttons.
pub fn kit(dark: bool) -> Kit {
    let mut k = Kit::neutral(dark);
    // Menus and selects round like the islands; everything else stays square.
    k.radius = Radius { xs: 2.0, sm: 4.0, md: CONTROL_R, lg: 8.0, xl: 8.0 };
    // One type scale: kit widgets (diff view, menus, dialogs, segmented controls) use gitux's
    // 12pt body, 11pt captions and 11.5pt mono rather than the kit's 13/14pt defaults.
    let ui = TextStyle::new(12.0, 400.0).lh(16.0);
    let medium = TextStyle { weight: 500.0, ..ui };
    let small = TextStyle::new(11.0, 400.0).lh(14.0);
    k.ty = rune_kit::Type {
        ui,
        ui_medium: medium,
        ui_compact: ui,
        small,
        small_medium: TextStyle { weight: 500.0, ..small },
        body: ui,
        body_medium: medium,
        text_small: ui,
        text_small_medium: medium,
        text_xsmall: small,
        text_xsmall_medium: TextStyle { weight: 500.0, ..small },
        mono: TextStyle::new(11.5, 400.0).mono().lh(16.0),
    };
    k.c.page = bg();
    k.c.bg_base = panel();
    k.c.bg_deep = bg();
    k.c.layer_01 = bg();
    k.c.bg_button_neutral = raised();
    k.c.bg_accent = accent();
    // Switches: plain fills. On is the light accent track with a dark knob, so the knob stays
    // visible; off is a raised grey track with a dimmer knob, ringed so it reads on the panel.
    k.c.knob_on = bg();
    k.c.knob = dim();
    k.c.layer_04 = raised();
    k.metrics.switch_look = Some(rune_kit::SwitchLook { track_border: 1.0, track_border_off: line(), ..rune_kit::SwitchLook::flat(&k) });
    k.c.border_muted = line();
    k.c.border_base = line();
    k.c.border_focus = accent();
    k.c.text_base = text();
    k.c.text_muted = dim();
    k.c.text_faint = faint();
    k.c.text_accent = accent();
    k.c.icon_accent = accent();
    k.c.border_active = accent();
    // Kit's info role is blue; diff selections and gaps tint with it.
    k.c.info = rune_kit::StateColors { bg: raised(), fg: text(), border: line(), icon: accent() };
    // Overlays: opaque, square, one hairline in the panel line colour (drawn at half alpha), no glow.
    // Menus and popovers sit on the dialogs' surface, a step above the islands.
    k.c.surface_raised = surface();
    k.c.hover = menu_hover();
    k.c.surface_raised_hover = menu_hover();
    // Controls' resting edges are quiet: a tonal fill does the work a bright outline did.
    k.c.std_border = oklch(0.34, 0.0, 0.0);
    k.c.surface_weak = field();
    k.c.border_strong = oklch(0.38, 0.0, 0.0);
    // A ticked box is a raised grey tile with a white tick, not a white block.
    k.metrics.checkbox = Some(rune_kit::CheckboxColors { fill: line(), border: Color::TRANSPARENT, mark: text() });
    k.metrics.field = Some(rune_kit::FieldMetrics { radius: CONTROL_R, ..rune_kit::FieldMetrics::kit(&k) });
    k.elevation.md = vec![rune::Shadow { y: 2.0, blur: 6.0, color: oklch(0.0, 0.0, 0.0).alpha(0.35), ..rune::Shadow::default() }];
    // Menus float on a hairline ring and a soft shadow.
    let ring = rune::Shadow { spread: 1.0, color: oklch(0.32, 0.0, 0.0), ..rune::Shadow::default() };
    let soft = rune::Shadow { y: 6.0, blur: 18.0, color: oklch(0.0, 0.0, 0.0).alpha(0.45), ..rune::Shadow::default() };
    k.elevation.floating = vec![ring, soft];
    // Dialogs: the same ring, a deeper shadow, and a darker scrim behind.
    let deep = rune::Shadow { y: 12.0, blur: 40.0, color: oklch(0.0, 0.0, 0.0).alpha(0.55), ..rune::Shadow::default() };
    // A lighter ring than the menus' so the dialog's edge reads against the dimmed window.
    let edge_ring = rune::Shadow { spread: 1.0, color: oklch(0.40, 0.0, 0.0), ..rune::Shadow::default() };
    k.elevation.overlay = vec![edge_ring, deep];
    // Dark enough that the window behind recedes and stops competing with the dialog.
    k.c.scrim = oklch(0.0, 0.0, 0.0).alpha(0.62);
    k.metrics.dialog = Some(rune_kit::DialogMetrics { radius: 8.0, padding: 16.0, title: Some(TextStyle::new(14.0, 600.0)) });
    k.metrics.menu = Some(rune_kit::MenuMetrics {
        padding: 6.0,
        standard_padding: 6.0,
        separator_above: 6.0,
        separator_below: 6.0,
        standard_separator_above: 6.0,
        standard_separator_below: 6.0,
        standard_inner_border: 1.0,
    });
    // Every menu, select and popover fills with the dialogs' surface, opaque and unblurred.
    k.metrics.popup_backdrop = Some(rune_kit::PopupBackdrop { sigma: 0.0, fill_alpha: 1.0, fill: Some(surface()) });
    // No animation anywhere: overlays, controls and hover/press snap.
    let still = rune::tok::motion::INSTANT;
    k.motion.control = still;
    k.motion.overlay = still;
    k.motion.disclosure = still;
    k.motion.hover = Some((rune::Anim::INSTANT, rune::Anim::INSTANT));
    k.motion.press = Some((rune::Anim::INSTANT, rune::Anim::INSTANT));
    k.elevation.button_neutral = Vec::new();
    k.elevation.button_contrast = Vec::new();
    let m = |height, padding_x, icon| ButtonMetrics { height, padding_x, radius: 4.0, icon };
    k.metrics.button = Some(BySize {
        mini: m(16.0, 6.0, 12.0),
        small: m(18.0, 8.0, 12.0),
        regular: m(22.0, 9.0, 14.0),
        large: m(26.0, 12.0, 16.0),
        extra_large: m(32.0, 14.0, 16.0),
    });
    // Menu rows on the same 22pt grid as every other row.
    k.metrics.popup_row = Some(rune_kit::PopupRowMetrics { height: ROW_H, radius: 4.0 });
    k.metrics.segmented = Some(SegmentedMetrics { height: 24.0, padding_x: 10.0, radius: CONTROL_R, inset: 2.0, gap: 0.0 });
    let m = |size, icon| IconButtonMetrics { size, radius: 4.0, icon };
    k.metrics.icon_button = Some(BySize {
        mini: m(16.0, 12.0),
        small: m(18.0, 12.0),
        regular: m(22.0, ICON),
        large: m(28.0, 16.0),
        extra_large: m(32.0, 16.0),
    });
    k
}

/// Space between islands and around the window's edge.
pub const GAP: f32 = 4.0;
/// Island corner radius.
pub const ISLAND_R: f32 = 5.0;

/// A panel floating on the well: filled, slightly rounded, clipped to its corners.
pub fn island(e: El) -> El {
    e.fill(bg()).radius(ISLAND_R).clip_rounded(ISLAND_R)
}

/// A 22pt ghost icon button with a tooltip.
pub fn icon_button(i: &'static rune::Icon, help: &str) -> IconButton {
    IconButton::new(i).variant(IconButtonVariant::GhostMuted).label(help).help(help)
}

/// An icon in the text's colour, at the grid's icon size.
pub fn glyph(i: &'static rune::Icon, color: Color) -> El {
    rune::icon(i, ICON).color(color)
}


/// A horizontal hairline.
pub fn hline() -> El {
    rune::el().w_full().h(1.0).fill(rule())
}

/// Dividers between a header and what it heads: present, but quieter than control edges.
pub fn rule() -> Color {
    oklch(0.24, 0.0, 0.0)
}

/// Marks `row` as selected: a tint, and an accent bar down its left edge.
pub fn selected(row: El) -> El {
    row.fill(selection()).radius(ROW_R)
}

/// A selected row's fill: a neutral step above hover, with no edge or bar.
pub fn selection() -> Color {
    oklch(0.29, 0.0, 0.0)
}

/// Corner radius of a list row's hover and selection, inside a list inset by [`LIST_INSET`].
pub const ROW_R: f32 = 4.0;
/// How far a list's rows sit in from its sides, so their rounded fills don't touch the edges.
pub const LIST_INSET: f32 = 4.0;

/// A section or field label: sentence case, small, dimmed.
pub fn label(label: &str) -> El {
    rune::text(label.to_owned()).font(SMALL).color(dim()).truncate()
}

/// A count after a heading, in monospace.
pub fn count(n: usize) -> El {
    rune::text(n.to_string()).font(MONO_SMALL).color(faint())
}

/// How text is rasterised. On Linux, rune's default draws unhinted outlines, which reads soft
/// beside the desktop's own text. `HintedGpu` hints as KDE and GNOME do (FreeType's light
/// autohint, `hintslight`, heights snapped to the pixel grid) but keeps pens on quarter pixels
/// across, as Qt does; `Hinted` rounds every pen to a whole pixel, which makes the gaps between
/// letters uneven. `GITUX_FONT_SMOOTHING` picks another: `hinted`, `hinted-gpu`, `rgb`,
/// `chromium`, `slug`.
pub fn font_smoothing() -> rune::FontSmoothing {
    use rune::FontSmoothing as F;
    match std::env::var("GITUX_FONT_SMOOTHING").as_deref() {
        Ok("hinted-gpu") => F::HintedGpu,
        Ok("rgb") => F::WindfoilRgb,
        Ok("chromium") => F::WindfoilChromium,
        Ok("slug") => F::Slug,
        Ok("hinted") => F::Hinted,
        _ if cfg!(target_os = "linux") => F::HintedGpu,
        _ => F::default(),
    }
}

/// The UI font: the desktop's own sans-serif as fontconfig resolves it (Noto Sans on KDE,
/// Cantarell or Adwaita Sans on GNOME), so gitux's text matches the windows around it, with the
/// bundled Inter behind it. `GITUX_FONT` names another family; `GITUX_FONT=bundled` keeps Inter.
pub fn sans_family() -> &'static str {
    let chosen = match std::env::var("GITUX_FONT") {
        Ok(f) if f == "bundled" => None,
        Ok(f) if !f.trim().is_empty() => Some(f.trim().to_string()),
        _ if cfg!(target_os = "linux") => std::process::Command::new("fc-match")
            .args(["-f", "%{family[0]}", "sans-serif"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|f| !f.is_empty() && !f.contains(',') && !f.contains('"')),
        _ => None,
    };
    match chosen {
        // Read once at startup; the families live as long as the app.
        Some(f) => Box::leak(format!("{f}, Inter").into_boxed_str()),
        None => "Inter",
    }
}

/// Menu rows with gitux's icons at their own 16 points: the kit draws `MenuItem::icon` at 14,
/// which blurs glyphs drawn on a 16-unit pixel grid.
pub trait MenuGlyph {
    fn glyph(self, icon: &'static rune::Icon) -> Self;
    /// A destructive row, its icon in the danger ink like its label.
    fn danger_glyph(self, icon: &'static rune::Icon) -> Self;
}

impl MenuGlyph for rune_kit::MenuItem {
    fn glyph(self, icon: &'static rune::Icon) -> Self {
        self.lead(rune::icon(icon, ICON).key("icon").color(dim()))
    }
    fn danger_glyph(self, icon: &'static rune::Icon) -> Self {
        self.danger(true).lead(rune::icon(icon, ICON).key("icon").color(danger()))
    }
}

/// The thumb every scrolling area shows: a thin pill over the area's right edge while its
/// content overflows, brighter and wider under the pointer, draggable, with the track paging.
pub fn scroll_bar_style() -> rune_kit::ScrollBarStyle {
    rune_kit::ScrollBarStyle::native(oklch(0.40, 0.0, 0.0), oklch(0.58, 0.0, 0.0))
        .inside()
        .always_visible()
        .width(6.0)
        .hover_width(8.0)
}

/// `viewport`, a finished vertical scroll area (children and all), with gitux's scroll bar.
#[track_caller]
pub fn scrolls(viewport: El) -> El {
    use rune_kit::ScrollBar;
    viewport.scroll_bar_styled(scroll_bar_style())
}
