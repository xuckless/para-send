//! The main window: the devices with more room, what came and went, and the few things there are to set.

use std::time::SystemTime;

use parallax::{
    gpui::{Global, MouseButton, Role},
    icons::icon,
    prelude::*,
    widgets::{ControlSize, Scaffold, Space, WindowChrome, i18n::Language},
};
use parallax_style::transition::{Props, TransitionExt as _};
use rust_i18n::t;

use crate::{
    devices::{Devices, aside, quiet},
    history::{Record, Way, ago},
    hub::{Errand, Hub},
    settings::SettingsPage,
    shell,
    theme::{self, Taste},
};

/// GNOME counts the shadow this draws around the window as part of it, 20 on each side.
const AROUND: f32 = if cfg!(target_os = "linux") { 40. } else { 0. };
pub const SIZE: (f32, f32) = (680. + AROUND, 460. + AROUND);
pub const MIN_SIZE: (f32, f32) = (520. + AROUND, 360. + AROUND);
/// From the edge of a group to what is in it. Its title stands over that.
pub const GROUP_PADDING: f32 = 12.;
const SIDEBAR_WIDTH: f32 = 176.;
/// The bar over the content.
const BAR_HEIGHT: f32 = 48.;
/// The height of a page's name in the sidebar, and what is between two.
const ROW: (f32, f32) = (28., 2.);
/// Over the sidebar: on a Mac the window's own buttons are there, elsewhere they have a bar to themselves.
const SIDEBAR_TOP: f32 = if cfg!(target_os = "macos") { BAR_HEIGHT } else { 10. };

/// What the window shows. There is one window, so one of these, set from anywhere.
#[derive(Clone, Copy, Default, PartialEq)]
pub enum Page {
    #[default]
    Devices,
    History,
    Settings,
}

impl Global for Page {}

const PAGES: [(Page, &str, &str); 3] = [
    (Page::Devices, "devices", "laptop"),
    (Page::History, "history", "clock"),
    (Page::Settings, "settings", "settings"),
];

pub struct MainWindow {
    hub: Entity<Hub>,
    devices: Entity<Devices>,
    settings: Entity<SettingsPage>,
    _theme: Option<Subscription>,
    _watched: [Subscription; 4],
}

impl MainWindow {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // First: what is made next already asks for it.
        let theme = theme::follow(window, cx);
        Self {
            devices: cx.new(|cx| Devices::new(hub.clone(), window, cx)),
            settings: cx.new(|cx| SettingsPage::new(hub.clone(), window, cx)),
            _theme: theme,
            _watched: [
                cx.observe(&hub, |_, _, cx| cx.notify()),
                cx.observe_global::<Page>(|_, cx| cx.notify()),
                cx.observe_global_in::<Taste>(window, |this, window, cx| this._theme = theme::follow(window, cx)),
                // Its fields hold words of their own.
                cx.observe_global_in::<Language>(window, |this, window, cx| {
                    this.settings = cx.new(|cx| SettingsPage::new(this.hub.clone(), window, cx));
                }),
            ],
            hub,
        }
    }

    fn sidebar(&self, here: Page, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (colors, radius) = (theme.colors, theme.radius);
        let side = Space::Related.px(window, cx);
        let is_asked = !self.hub.read(cx).asks.is_empty();
        div()
            .id("sidebar")
            .relative()
            .flex_none()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .px(side)
            .flex()
            .flex_col()
            .bg(theme.material.sidebar.fill())
            .border_r_1()
            .border_color(colors.border)
            .role(Role::TabList)
            .child(
                div()
                    .id("sidebar-bar")
                    .h(px(SIDEBAR_TOP))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .child(
                // Behind the page that is open, and glides there.
                div()
                    .id("here")
                    .absolute()
                    .left(side)
                    .right(side)
                    .top(px(SIDEBAR_TOP
                        + (ROW.0 + ROW.1) * PAGES.iter().position(|(page, ..)| *page == here).unwrap_or(0) as f32))
                    .h(px(ROW.0))
                    .rounded(radius.md)
                    .bg(colors.muted)
                    .transition(Props::INSET, theme.motion.indicator.clone()),
            )
            .children(PAGES.map(|(page, name, sign)| {
                let is_here = page == here;
                div()
                    .id(name)
                    .relative()
                    .h(px(ROW.0))
                    .px(Space::Tight.px(window, cx))
                    .mb(px(ROW.1))
                    .flex()
                    .items_center()
                    .gap(Space::Tight.px(window, cx))
                    .rounded(radius.md)
                    .text_size(theme.text.body.size)
                    .role(Role::Tab)
                    .aria_label(t!(name))
                    .aria_selected(is_here)
                    .tab_index(0)
                    .focus_visible(move |style| style.border_1().border_color(colors.ring))
                    .on_click(move |_, _, cx| cx.set_global(page))
                    .child(icon(sign).size(px(15.)).color(if is_here {
                        colors.primary
                    } else {
                        colors.muted_foreground
                    }))
                    .child(t!(name).into_owned())
                    // Someone waits for an answer, over there.
                    .when(page == Page::Devices && !is_here && is_asked, |row| {
                        row.child(div().ml_auto().size(px(8.)).rounded_full().bg(colors.primary))
                    })
            }))
    }

    fn history(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let hub = self.hub.read(cx);
        let history = &hub.history;
        if history.is_empty() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(quiet(t!("history.none").into_owned(), cx))
                .into_any_element();
        }
        let rows = history.iter().enumerate().map(|(index, record)| {
            let Record { at, device, id, title, way, items } = record;
            // A clock set back makes it the future; that's now too.
            let when = ago(SystemTime::now().duration_since(*at).unwrap_or_default());
            let (sign, whom) = match way {
                Way::Sent => ("arrow-up", t!("history.to", device = device, when = when)),
                Way::Received => ("arrow-down", t!("history.from", device = device, when = when)),
            };
            let show = items.first().cloned().map(|item| {
                small(("show", index), "card.show")
                    .on_click(move |_: &ClickEvent, _, cx| {
                        // Moved or deleted since: where it was is the next best thing.
                        let there = item.ancestors().find(|place| place.exists());
                        cx.reveal_path(there.unwrap_or(&item));
                    })
                    .into_any_element()
            });
            let there = hub.near.iter().find(|device| Some(device.id) == *id).cloned();
            let again = there.filter(|_| *way == Way::Sent && !items.is_empty()).map(|device| {
                let items = items.clone();
                small(("again", index), "history.again").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.set_global(Page::Devices);
                    this.hub.update(cx, |hub, cx| hub.run(Errand::Files(items.clone()), device.clone(), cx));
                }))
            });
            let end = div().flex().gap(Space::Tight.px(window, cx)).children(again).children(show);
            row(Some(sign), title.clone(), Some(whom.into_owned()), Some(end.into_any_element()), window, cx)
        });
        group(rows, cx).into_any_element()
    }
}

pub fn small(id: impl Into<ElementId>, label: &str) -> Button {
    Button::new(id)
        .variant(ButtonVariant::Secondary)
        .size(ControlSize::Medium)
        .label(t!(label))
        .accessibility_label(t!(label))
}

/// Rows on one rounded surface, a hairline between them.
pub fn group(rows: impl IntoIterator<Item = Div>, cx: &App) -> Div {
    let theme = cx.theme();
    let line = theme.colors.border;
    div().flex_none().px(px(GROUP_PADDING)).rounded(theme.radius.lg).bg(theme.colors.accent).children(
        rows.into_iter()
            .enumerate()
            .map(move |(index, row)| if index == 0 { row } else { row.border_t_1().border_color(line) }),
    )
}

pub fn row(
    sign: Option<&'static str>,
    title: String,
    about: Option<String>,
    end: Option<AnyElement>,
    window: &Window,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    div()
        .min_h(px(44.))
        .py(Space::Tight.px(window, cx))
        .flex()
        .items_center()
        .gap(Space::Related.px(window, cx))
        .children(sign.map(|sign| icon(sign).size(px(15.)).color(theme.colors.muted_foreground)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_size(theme.text.body.size).child(title))
                .children(about.map(|about| aside(about, cx).line_clamp(2))),
        )
        .children(end)
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Only looked at: `default_global` would count as a change, and draw this again for ever.
        let page = cx.try_global::<Page>().copied().unwrap_or_default();
        let sidebar = self.sidebar(page, window, cx);
        let content = match page {
            Page::Devices => self.devices.clone().into_any_element(),
            Page::History => scrolled("history", self.history(window, cx), window, cx),
            Page::Settings => scrolled("settings", self.settings.clone().into_any_element(), window, cx),
        };
        let title = PAGES.iter().find(|(there, ..)| *there == page).map_or("", |(_, name, _)| name);
        let can_clear = page == Page::History && !self.hub.read(cx).history.is_empty();
        let clear = can_clear.then(|| {
            small("clear-history", "clear").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.hub.update(cx, |hub, cx| hub.clear_history(cx));
            }))
        });
        let theme = cx.theme();
        let heading = div()
            .flex_1()
            .min_w_0()
            .px(Space::Group.px(window, cx))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(theme.text.title.size)
                    .font_weight(theme.text.title.weight)
                    .child(t!(title).into_owned()),
            )
            .children(clear);
        // One bar over the page: the window's own where this app draws that, else one of ours under the system's.
        let (in_frame, in_page) = if draws_frame(window) { (Some(heading), None) } else { (None, Some(heading)) };
        let content = div()
            .on_action(|_: &shell::CloseWindow, window, _| window.remove_window())
            .size_full()
            .flex()
            .text_color(theme.colors.foreground)
            .child(sidebar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .bg(theme.colors.background)
                    .children(in_page.map(|heading| {
                        div()
                            .id("bar")
                            .flex_none()
                            .h(px(BAR_HEIGHT))
                            .flex()
                            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                            .child(heading)
                    }))
                    .child(
                        div()
                            // Another page is another element, and comes up once.
                            .id(title)
                            .flex_1()
                            .min_h_0()
                            .child(content)
                            .transition(Props::OPACITY, theme.motion.open.clone())
                            .starting_style(|style| style.opacity(0.)),
                    ),
            );
        if cfg!(target_os = "macos") {
            return content.into_any_element();
        }
        // Where the desktop gives a window no frame, as GNOME does, this draws one with the window's buttons.
        let mut frame = Scaffold::new("frame").fixed().body_margin(px(0.)).child(content);
        if let Some(heading) = in_frame {
            // The bar has room at its side already, and the title stands over the page.
            let room = theme.layout.scaffold.title_bar_padding;
            frame = frame.title_bar_child(div().w(px(SIDEBAR_WIDTH) - room)).title_bar_child(heading);
        }
        frame.into_any_element()
    }
}

/// Whether the window's bar is drawn here and not by the desktop.
fn draws_frame(window: &Window) -> bool {
    WindowChrome::Native.draws_bar(window)
}

fn scrolled(id: &'static str, content: AnyElement, window: &Window, cx: &App) -> AnyElement {
    let side = Space::Group.px(window, cx);
    let top = if draws_frame(window) { side } else { px(0.) };
    div().id(id).size_full().overflow_y_scroll().px(side).pb(side).pt(top).child(content).into_any_element()
}
