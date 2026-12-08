//! gitux's look: dense, square and flat. Hairline rules split panes, rows are 22 points tall,
//! selection is a tint with a 2 point accent bar on its left edge, and nothing is rounded
//! beyond a 2 point corner on chips and buttons.

use rune::tok::{self, TextStyle};
use rune::{Color, El, oklch};
use rune_kit::{BySize, ButtonMetrics, Kit, Radius};

/// The main area behind the history and diffs.
pub fn bg() -> Color {
    oklch(0.165, 0.004, 260.0)
}
/// The sidebar and file lists.
pub fn panel() -> Color {
    oklch(0.185, 0.004, 260.0)
}
/// Fields and header strips.
pub fn raised() -> Color {
    oklch(0.215, 0.005, 260.0)
}
/// One-pixel rules between panes and under headers.
pub fn line() -> Color {
    oklch(0.27, 0.005, 260.0)
}
pub fn text() -> Color {
    oklch(0.93, 0.0, 0.0)
}
pub fn dim() -> Color {
    oklch(0.68, 0.005, 260.0)
}
pub fn faint() -> Color {
    oklch(0.50, 0.005, 260.0)
}
pub fn accent() -> Color {
    oklch(0.66, 0.16, 252.0)
}
pub fn danger() -> Color {
    oklch(0.66, 0.19, 25.0)
}

/// Every list row: commits, files, refs.
pub const ROW_H: f32 = 22.0;
/// Header strips over lists and panes.
pub const STRIP_H: f32 = 28.0;

pub const BODY: TextStyle = TextStyle::new(12.0, 400.0);
pub const STRONG: TextStyle = TextStyle::new(12.0, 600.0);
pub const SMALL: TextStyle = TextStyle::new(11.0, 500.0);
/// Section and column headings, in capitals.
pub const CAPS: TextStyle = TextStyle::new(10.0, 650.0);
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
    k.radius = Radius { xs: 0.0, sm: 2.0, md: 2.0, lg: 3.0, xl: 3.0 };
    k.c.page = bg();
    k.c.bg_base = panel();
    k.c.bg_deep = bg();
    k.c.layer_01 = bg();
    k.c.bg_button_neutral = raised();
    k.c.bg_accent = accent();
    k.c.border_muted = line();
    k.c.border_base = line();
    k.c.border_focus = accent();
    k.c.text_base = text();
    k.c.text_muted = dim();
    k.c.text_faint = faint();
    k.elevation.button_neutral = Vec::new();
    k.elevation.button_contrast = Vec::new();
    let m = |height, padding_x, icon| ButtonMetrics { height, padding_x, radius: 2.0, icon };
    k.metrics.button = Some(BySize {
        mini: m(16.0, 6.0, 12.0),
        small: m(18.0, 8.0, 12.0),
        regular: m(22.0, 9.0, 14.0),
        large: m(26.0, 12.0, 16.0),
        extra_large: m(32.0, 14.0, 16.0),
    });
    k
}

/// A horizontal hairline.
pub fn hline() -> El {
    rune::el().w_full().h(1.0).fill(line())
}

/// A vertical hairline.
pub fn vline() -> El {
    rune::el().w(1.0).self_stretch().fill(line())
}

/// Marks `row` as selected: a tint, and an accent bar down its left edge.
pub fn selected(row: El) -> El {
    row.fill(accent().alpha(0.16)).border_sides([0.0, 0.0, 0.0, 2.0], accent())
}

/// A heading in capitals.
pub fn caps(label: &str) -> El {
    rune::text(label.to_uppercase()).font(CAPS).color(faint()).truncate()
}

/// A count after a heading, in monospace.
pub fn count(n: usize) -> El {
    rune::text(n.to_string()).font(MONO_SMALL).color(faint())
}
