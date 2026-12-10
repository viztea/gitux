//! One look for every dialog: a header with the dialog's icon, its title and a close button;
//! an optional line of explanation; the body; and a footer of buttons on the right, the main
//! one filled (white, or red when it destroys something), Cancel outlined.

use rune::{El, TextStyle, col, el, row, text};
use rune_kit::{Dialog, Kit};

use crate::State;
use crate::style;

/// What a footer button does to the eye.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tone {
    /// The dialog's main action: filled white.
    Primary,
    /// A main action that destroys something: filled red.
    Danger,
    /// Cancel and the like: outlined.
    Plain,
}

/// A footer button.
pub(crate) fn button(key: &str, label: &str, tone: Tone) -> El {
    let (fill, ink, border) = match tone {
        Tone::Primary => (style::accent(), style::bg(), style::accent()),
        Tone::Danger => (style::danger(), rune::oklch(0.98, 0.0, 0.0), style::danger()),
        Tone::Plain => (rune::Color::TRANSPARENT, style::text(), style::edge()),
    };
    let hover = match tone {
        Tone::Plain => style::raised(),
        _ => fill.alpha(0.88),
    };
    row()
        .key(key.to_string())
        .h(28.0)
        .px(14.0)
        .center()
        .radius(5.0)
        .fill(fill)
        .border(1.0, border)
        .hover(hover)
        .press(hover)
        .paint_contained_self()
        .child(text(label.to_string()).font(TextStyle::new(12.0, 500.0)).color(ink))
}

/// A footer button that can't be pressed now: faded, with no action.
/// A button that can't be pressed yet: an outline with faint ink, whatever its tone, so it
/// reads as unavailable rather than as a dim version of the main action.
pub(crate) fn disabled(key: &str, label: &str, _tone: Tone) -> El {
    row()
        .key(key.to_string())
        .h(28.0)
        .px(14.0)
        .center()
        .radius(5.0)
        .border(1.0, style::line())
        .paint_contained_self()
        .child(text(label.to_string()).font(TextStyle::new(12.0, 500.0)).color(style::faint()))
}

/// A labelled field: the label above a boxed single-line input.
pub(crate) fn field(label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(style::label(label))
        .child(
            row()
                .w_full()
                .h(30.0)
                .px(8.0)
                .items_center()
                .radius(5.0)
                .fill(style::bg())
                .border(1.0, style::edge())
                .child(input.grow(1.0)),
        )
}

/// A labelled field for several lines: the box grows with what's typed in it.
pub(crate) fn area(label: &str, input: El) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(style::label(label))
        .child(col().w_full().px(8.0).py(6.0).radius(5.0).fill(style::bg()).border(1.0, style::edge()).child(input))
}

/// A dialog in gitux's look; see the module.
pub(crate) struct Modal {
    key: String,
    title: String,
    icon: &'static rune::Icon,
    tint: rune::Color,
    description: Option<String>,
    width: f32,
    height: Option<f32>,
    body: Vec<El>,
    footer_left: Option<El>,
    actions: Vec<El>,
    flush: bool,
    on_close: fn(&mut State),
}

impl Modal {
    pub(crate) fn new(key: &str, title: impl Into<String>, icon: &'static rune::Icon, on_close: fn(&mut State)) -> Self {
        Modal {
            key: key.to_string(),
            title: title.into(),
            icon,
            tint: style::dim(),
            description: None,
            width: 420.0,
            height: None,
            body: Vec::new(),
            footer_left: None,
            actions: Vec::new(),
            flush: false,
            on_close,
        }
    }

    /// Draws the header icon in `c`: the danger red for a destructive dialog.
    pub(crate) fn tint(mut self, c: rune::Color) -> Self {
        self.tint = c;
        self
    }

    pub(crate) fn description(mut self, d: impl Into<String>) -> Self {
        self.description = Some(d.into());
        self
    }

    pub(crate) fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }

    /// A fixed height, for a dialog whose body scrolls; otherwise it fits its content.
    pub(crate) fn height(mut self, h: f32) -> Self {
        self.height = Some(h);
        self
    }

    pub(crate) fn child(mut self, e: El) -> Self {
        self.body.push(e);
        self
    }

    /// A body that runs to the dialog's edges, for lists that draw their own rows.
    pub(crate) fn flush(mut self) -> Self {
        self.flush = true;
        self
    }

    /// Something at the footer's left, across from the buttons.
    pub(crate) fn footer_left(mut self, e: El) -> Self {
        self.footer_left = Some(e);
        self
    }

    /// A footer button, after those already added (put the main one last).
    pub(crate) fn action(mut self, b: El) -> Self {
        self.actions.push(b);
        self
    }

    pub(crate) fn build(self, k: &Kit, layer: &mut Vec<El>) {
        let on_close = self.on_close;
        let close = row()
            .key(format!("{}-close", self.key))
            .size(24.0, 24.0)
            .center()
            .radius(4.0)
            .help("Close (Esc)")
            .hover(style::raised())
            .paint_contained_self()
            .child(rune::icon(&crate::icons::CLOSE, style::ICON).color(style::dim()))
            .on_press(move |s: &mut State| on_close(s));
        let head = row()
            .key("modal-head")
            .w_full()
            .h(44.0)
            .pl(16.0)
            .pr(10.0)
            .gap(10.0)
            .items_center()
            .child(rune::icon(self.icon, style::ICON).color(self.tint))
            .child(text(self.title.clone()).font(TextStyle::new(13.5, 600.0)).color(style::text()).truncate().grow(1.0).min_w(0.0))
            .child(close);
        let mut body = col().key("modal-body").w_full();
        body = if self.flush { body } else { body.px(16.0).pt(14.0).pb(16.0).gap(12.0) };
        if let Some(d) = self.description {
            let d = text(d).font(TextStyle { line_height: 18.0, ..style::BODY }).color(style::dim()).w_full().wrap();
            // A flush body still sets its explanation in from the edges.
            body = body.child(if self.flush { col().w_full().px(16.0).py(10.0).child(d) } else { d });
        }
        let grows = self.height.is_some();
        for e in self.body {
            body = body.child(e);
        }
        if grows {
            body = body.grow(1.0).min_h(0.0);
        }
        let mut footer = row().key("modal-footer").w_full().gap(8.0).items_center();
        if let Some(l) = self.footer_left {
            footer = footer.child(l);
        }
        footer = footer.child(el().grow(1.0));
        for a in self.actions {
            footer = footer.child(a);
        }
        let mut d = Dialog::new(self.key, self.title)
            .header(false)
            .body_padded(false)
            .width(self.width)
            .modal(true)
            .open(true)
            .on_close(move |s: &mut State| on_close(s))
            .child(head)
            .child(style::hline())
            .child(body)
            .footer(footer)
            .footer_fill(style::panel());
        d = match self.height {
            Some(h) => d.height(h),
            None => d.fit(),
        };
        // The dialog's panel on its own, lighter surface.
        let mut k = k.clone();
        k.c.layer_01 = style::surface();
        d.build(&k, layer);
    }
}
