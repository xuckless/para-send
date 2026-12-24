//! The small window at the tray icon: the devices, and a way to everything else.

use parallax::{prelude::*, widgets::Space};

use crate::{
    devices::{Devices, quiet},
    hub::Hub,
    shell, theme,
};

actions!(para_send, [Dismiss]);

/// Always this, whatever happens in it. A second row of devices shows its top, which says there is more.
pub const SIZE: (f32, f32) = (300., 326.);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Dismiss, Some("Popover"))]);
}

pub struct Popover {
    hub: Entity<Hub>,
    devices: Entity<Devices>,
    _theme: Option<Subscription>,
}

impl Popover {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let devices = cx.new(|cx| Devices::new(hub.clone(), window, cx));
        Self { hub, devices, _theme: theme::follow(window, cx) }
    }
}

impl Render for Popover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = self.hub.read(cx).my_name().to_owned();
        let menu = shell::menu(cx);
        let theme = cx.theme();
        let colors = theme.colors;
        div()
            .key_context("Popover")
            .on_action(cx.listener(|_, _: &Dismiss, _, cx| shell::close_popover(cx)))
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .map(|popover| {
                if theme::HERE.draws_edge {
                    popover.rounded(theme.radius.lg).border_1().border_color(colors.border).bg(colors.background)
                } else {
                    popover.bg(theme.material.sidebar.fill())
                }
            })
            .text_color(colors.foreground)
            .child(div().flex_1().min_h_0().child(self.devices.clone()))
            .child(
                div()
                    .pl(Space::Group.px(window, cx))
                    .pr(Space::Related.px(window, cx))
                    .pb(Space::Tight.px(window, cx))
                    .flex()
                    .items_center()
                    .child(quiet(format!("Visible as {name}"), cx).flex_1().min_w_0())
                    .child(menu),
            )
    }
}
