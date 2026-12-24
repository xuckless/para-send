//! Each OS's own look, in the accent colour the person chose there.

use parallax::{
    gpui::WindowBackgroundAppearance,
    platform::{behaviour::device_behaviour, observe_system_colors},
    prelude::*,
    widgets::{ButtonPart, ControlSize, Material, MenuPart, State, StateStyle},
};
use parallax_looks::Look;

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

/// Follows the OS's appearance and accent for as long as the answer lives.
pub fn follow(window: &mut Window, cx: &mut App) -> Option<Subscription> {
    let row = device_behaviour().inspect_err(|error| log::error!("no theme for this device: {error}")).ok()?;
    Some(observe_system_colors(window, cx, move |system, window, cx| {
        let mut theme = HERE.look.theme_dynamic(Appearance::of_window(window.appearance()), &row, &system);
        // The Mac look doesn't read it yet.
        if cfg!(target_os = "macos") {
            theme.colors.primary = system.accent;
            theme.colors.primary_hover = system.accent;
            theme.colors.primary_foreground = system.accent_text;
        }
        skin(&mut theme);
        theme.set(cx);
    }))
}

/// Our own cut of the widgets, over any look: flat, one hairline, and a step up in lightness for what is raised, hovered
/// or held. The accent is left for the one thing to press.
fn skin(theme: &mut Theme) {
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
    theme.styles.button = std::mem::take(&mut theme.styles.button)
        .all(|sheet| sheet.part(ButtonPart::Surface, |style| style.rounded(radius.md)))
        .variant(ButtonVariant::Ghost, |sheet| sheet.part_state(ButtonPart::Surface, State::Hovered, raised));
}
