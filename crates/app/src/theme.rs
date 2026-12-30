//! Each OS's own look, in the accent colour the person chose there.

use parallax::{
    gpui::{self, FontWeight, Global, WindowAppearance, WindowBackgroundAppearance, relative},
    platform::{SystemColors, behaviour::device_behaviour, observe_system_colors},
    prelude::*,
    widgets::{
        ButtonPart, ControlSize, Material, MenuPart, ScrollbarPart, SegmentedPart, SelectPart, State, StateStyle,
        TogglePart, text_field::TextFieldPart,
    },
};
use parallax_looks::Look;
use serde::{Deserialize, Serialize};

/// How the app looks on this OS, and what the popover is made of. A Mac rounds, edges and shades the window itself.
pub const HERE: Style = if cfg!(target_os = "macos") {
    Style { look: Look::LaptopLiquid27, background: WindowBackgroundAppearance::Blurred, draws_edge: false }
} else if cfg!(target_os = "windows") {
    Style { look: Look::Doors11, background: WindowBackgroundAppearance::Transparent, draws_edge: true }
} else {
    Style { look: Look::Donux, background: WindowBackgroundAppearance::Transparent, draws_edge: true }
};

pub struct Style {
    look: Look,
    pub background: WindowBackgroundAppearance,
    pub draws_edge: bool,
}

/// What the person likes, over what the OS says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Taste {
    pub brightness: Brightness,
    pub colour: Colour,
}

impl Global for Taste {}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Brightness {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Colour {
    #[default]
    System,
    Green,
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Graphite,
}

/// On light and on dark.
type Shades = (u32, u32);

impl Colour {
    /// Its name, and its shades: each reads as text where it is used, and carries white or black text itself.
    pub const ALL: [(Self, &str, Option<Shades>); 8] = [
        (Self::System, "set.system", None),
        (Self::Green, "colour.green", Some((0x0a7f63, 0x35d0a4))),
        (Self::Blue, "colour.blue", Some((0x0a66e0, 0x6aaeff))),
        (Self::Purple, "colour.purple", Some((0x7d3fc0, 0xc39bf5))),
        (Self::Pink, "colour.pink", Some((0xc42d63, 0xff8fb5))),
        (Self::Red, "colour.red", Some((0xc62a20, 0xff8a80))),
        (Self::Orange, "colour.orange", Some((0xb04f08, 0xffa45c))),
        (Self::Graphite, "colour.graphite", Some((0x5b6068, 0xb8bdc5))),
    ];

    pub fn on(self, appearance: Appearance) -> Option<Hsla> {
        let (light, dark) = Self::ALL.iter().find(|(colour, ..)| *colour == self)?.2?;
        Some(rgb(if appearance == Appearance::Dark { dark } else { light }).into())
    }
}

/// Dresses the app to `taste`. Windows follow it by observing [`Taste`] and calling [`follow`] again.
pub fn set_taste(taste: Taste, cx: &mut App) {
    // A Mac draws the edges and the glass of a window itself, and has to be told.
    cx.set_window_appearance(match taste.brightness {
        Brightness::System => None,
        Brightness::Light => Some(WindowAppearance::Light),
        Brightness::Dark => Some(WindowAppearance::Dark),
    });
    cx.set_global(taste);
}

/// Follows the OS's appearance and accent, and the person's own, for as long as the answer lives.
pub fn follow(window: &mut Window, cx: &mut App) -> Option<Subscription> {
    let row = device_behaviour().inspect_err(|error| log::error!("no theme for this device: {error}")).ok()?;
    Some(observe_system_colors(window, cx, move |mut system, window, cx| {
        let taste = cx.try_global::<Taste>().copied().unwrap_or_default();
        let appearance = match taste.brightness {
            Brightness::System => Appearance::of_window(window.appearance()),
            Brightness::Light => Appearance::Light,
            Brightness::Dark => Appearance::Dark,
        };
        if let Some(accent) = taste.colour.on(appearance) {
            system.accent = accent;
            system.accent_text = if appearance == Appearance::Dark { gpui::black() } else { gpui::white() };
        }
        let mut theme = HERE.look.theme_dynamic(appearance, &row, &system);
        if cfg!(target_os = "macos") {
            accent(&mut theme, &system);
        } else if cfg!(target_os = "linux") {
            // The look's own are too heavy for a page that is mostly cards, and too faint to read at our small size.
            theme.colors.accent = theme.colors.foreground.opacity(0.05);
            theme.colors.muted_foreground = theme.colors.foreground.opacity(0.75);
        }
        skin(&mut theme);
        if cfg!(target_os = "linux") {
            compact(&mut theme);
        }
        theme.set(cx);
    }))
}

/// The Mac look has the system's first blue in it, wherever it shows an accent.
fn accent(theme: &mut Theme, system: &SystemColors) {
    let (accent, text) = (system.accent, system.accent_text);
    theme.colors.primary = accent;
    theme.colors.primary_hover = accent;
    theme.colors.primary_active = accent.opacity(0.8);
    theme.colors.primary_foreground = text;
    theme.styles.switch =
        std::mem::take(&mut theme.styles.switch)
            .part_state(TogglePart::Indicator, State::Checked, move |style| style.bg(accent));
    theme.styles.segmented = std::mem::take(&mut theme.styles.segmented)
        .part(SegmentedPart::Thumb, move |style| style.bg(accent))
        .part_state(SegmentedPart::Label, State::Selected, move |style| style.text_color(text));
}

/// Our own cut of the widgets, over any look: flat, one hairline, and a step up in lightness for what is raised, hovered
/// or held. The accent is left for the one thing to press.
fn skin(theme: &mut Theme) {
    theme.colors.ring = theme.colors.primary.opacity(0.6);
    let (colors, radius) = (theme.colors, theme.radius);
    let veil = |strength: f32| colors.foreground.opacity(strength);
    // Everything here is used with a pointer, so a row is as high as it looks.
    theme.size.min_touch_target = px(24.);
    theme.size.controls[ControlSize::Medium as usize].height = px(26.);
    theme.colors.secondary = veil(0.1);
    theme.colors.secondary_hover = veil(0.15);
    theme.colors.secondary_active = veil(0.2);

    theme.material.menu = Material::Solid(colors.surface);
    let raised = |style: StateStyle| style.bg(veil(0.1));
    let plain = |style: StateStyle| style.text_color(colors.foreground);
    theme.styles.menu = std::mem::take(&mut theme.styles.menu)
        .part(MenuPart::Surface, |style| style.rounded(radius.lg).border_1().border_color(veil(0.12)).shadow_lg())
        // No menu here has check marks, and their room would push every word aside.
        .part(MenuPart::Check, |style| style.hidden())
        .part(MenuPart::Item, |style| style.rounded(radius.md).h(px(24.)))
        .part_state(MenuPart::Item, State::Hovered, raised)
        .part_state(MenuPart::Item, State::Selected, raised)
        .part_state(MenuPart::ItemLabel, State::Hovered, plain);
    theme.styles.text_field = std::mem::take(&mut theme.styles.text_field)
        .part(TextFieldPart::Field, |style| style.min_h(px(26.)).py(px(3.)).px(px(8.)).rounded(radius.md));
    // Or the feet of a y are cut off.
    theme.styles.segmented = std::mem::take(&mut theme.styles.segmented)
        .part(SegmentedPart::Label, |style| style.line_height(relative(1.4)));
    theme.styles.select = std::mem::take(&mut theme.styles.select)
        .part(SelectPart::Value, |style| style.line_height(relative(1.4)))
        .part(SelectPart::Option, |style| style.line_height(relative(1.4)));
    theme.styles.button = std::mem::take(&mut theme.styles.button)
        .all(|sheet| sheet.part(ButtonPart::Surface, |style| style.rounded(radius.md)))
        .variant(ButtonVariant::Ghost, |sheet| sheet.part_state(ButtonPart::Surface, State::Hovered, raised));
}

/// GNOME's sizes are cut for whole pages and for fingers. This is a small window used with a pointer, so its words and
/// controls are as large as on the other systems.
fn compact(theme: &mut Theme) {
    let text = &mut theme.text;
    for style in [
        &mut text.display,
        &mut text.title,
        &mut text.body,
        &mut text.body_small,
        &mut text.label_large,
        &mut text.label,
        &mut text.label_small,
        &mut text.caption,
        &mut text.caption_small,
    ] {
        // 14.7 becomes 13, and 12.2 becomes 11.
        style.size = (style.size * 0.885).round();
        style.line_height = style.line_height.max(1.4);
        style.weight = FontWeight(style.weight.0.min(FontWeight::SEMIBOLD.0));
    }
    for control in &mut theme.size.controls {
        control.padding_x = control.padding_x.min(px(12.));
        control.icon_size = px(14.);
    }
    for toggle in &mut theme.size.toggles {
        (toggle.switch_width, toggle.switch_height, toggle.switch_inset) = (px(36.), px(20.), px(2.));
    }
    theme.size.nav.segmented_height = px(26.);
    theme.size.nav.segmented_inset = px(2.);
    theme.layout.scaffold.title_bar_height = px(42.);
    let veil = |strength: f32| theme.colors.foreground.opacity(strength);
    (theme.colors.secondary, theme.colors.secondary_hover, theme.colors.secondary_active) =
        (veil(0.07), veil(0.11), veil(0.16));
    if theme.appearance == Appearance::Dark {
        // The look's is darker than the sidebar, so the page that is open would be a hole in it.
        theme.colors.muted = veil(0.09);
    }
    theme.styles.button = std::mem::take(&mut theme.styles.button)
        .all(|sheet| sheet.part(ButtonPart::Label, |style| style.font_weight(FontWeight::MEDIUM)));
    // The look's own heights, of which a list knows nothing: it is as high as its rows would be at the control's height,
    // so higher ones overflow it, and it shows a scroll bar.
    theme.styles.select = std::mem::take(&mut theme.styles.select)
        .part(SelectPart::Surface, |style| style.p(px(4.)).rounded(theme.radius.lg))
        .part(SelectPart::Option, |style| style.min_h(px(26.)).rounded(theme.radius.md));
    theme.styles.menu = std::mem::take(&mut theme.styles.menu)
        .part(MenuPart::Surface, |style| style.p(px(4.)))
        .part(MenuPart::Item, |style| style.min_h(px(26.)).h(px(26.)));
    theme.styles.text_field = std::mem::take(&mut theme.styles.text_field)
        // At least a button's height, by `skin`. The look's fixed one cuts a field of several lines off after the first.
        .part(TextFieldPart::Field, |style| style.h_auto().bg(veil(0.05)));
    theme.styles.segmented =
        std::mem::take(&mut theme.styles.segmented).part(SegmentedPart::Segment, |style| style.px(px(10.)));
    // Only its thumb: the look's strip behind that is a white bar in a field.
    theme.styles.scrollbar = std::mem::take(&mut theme.styles.scrollbar).part(ScrollbarPart::Track, |style| {
        style.bg(gpui::transparent_black()).border_color(gpui::transparent_black())
    });
}
