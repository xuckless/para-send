//! The main window: the devices with more room, what came and went, and the few things there are to set.

use std::{path::Path, time::SystemTime};

use para_send_core::DeviceId;
use parallax::{
    gpui::{MouseButton, PathPromptOptions, Role},
    icons::icon,
    prelude::*,
    widgets::{
        ControlSize, Space,
        text_field::{TextField, TextFieldEvent},
    },
};

use crate::{
    devices::{Devices, quiet, sentence},
    history::{Record, Way, ago},
    hub::{Adding, Hub},
    shell, theme,
};

pub const SIZE: (f32, f32) = (680., 460.);
pub const MIN_SIZE: (f32, f32) = (520., 360.);
const SIDEBAR_WIDTH: f32 = 176.;
/// The bar over the content, and what the window's own buttons need over the sidebar.
const BAR_HEIGHT: f32 = 48.;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Devices,
    History,
    Settings,
}

const PAGES: [(Page, &str, &str); 3] = [
    (Page::Devices, "Devices", "laptop"),
    (Page::History, "History", "clock"),
    (Page::Settings, "Settings", "settings"),
];

pub struct MainWindow {
    hub: Entity<Hub>,
    devices: Entity<Devices>,
    page: Page,
    address: Entity<TextField>,
    _theme: Option<Subscription>,
    _hub: Subscription,
}

impl MainWindow {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| {
            TextField::new("address", cx).label("Address of a computer").placeholder("10.0.0.5 or studio.example")
        });
        cx.subscribe_in(&address, window, |this, _, event: &TextFieldEvent, window, cx| {
            if matches!(event, TextFieldEvent::Submit) {
                this.add(window, cx);
            }
        })
        .detach();
        Self {
            devices: cx.new(|cx| Devices::new(hub.clone(), window, cx)),
            page: Page::Devices,
            address,
            _theme: theme::follow(window, cx),
            _hub: cx.observe(&hub, |_, _, cx| cx.notify()),
            hub,
        }
    }

    fn sidebar(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let (colors, radius) = (theme.colors, theme.radius);
        div()
            .id("sidebar")
            .flex_none()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .px(Space::Related.px(window, cx))
            .flex()
            .flex_col()
            .bg(theme.material.sidebar.fill())
            .border_r_1()
            .border_color(colors.border)
            .role(Role::TabList)
            .child(
                div()
                    .id("sidebar-bar")
                    .h(px(BAR_HEIGHT))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move()),
            )
            .children(PAGES.map(|(page, name, sign)| {
                let is_here = page == self.page;
                div()
                    .id(name)
                    .h(px(28.))
                    .px(Space::Tight.px(window, cx))
                    .mb(px(2.))
                    .flex()
                    .items_center()
                    .gap(Space::Tight.px(window, cx))
                    .rounded(radius.md)
                    .text_size(theme.text.body.size)
                    .role(Role::Tab)
                    .aria_label(name)
                    .aria_selected(is_here)
                    .tab_index(0)
                    .when(is_here, |row| row.bg(colors.muted))
                    .focus_visible(move |style| style.border_1().border_color(colors.ring))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.page = page;
                        cx.notify();
                    }))
                    .child(icon(sign).size(px(15.)).color(if is_here {
                        colors.primary
                    } else {
                        colors.muted_foreground
                    }))
                    .child(name)
            }))
    }

    fn history(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let history = &self.hub.read(cx).history;
        if history.is_empty() {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(quiet("What you send and receive will be listed here", cx))
                .into_any_element();
        }
        let rows = history.iter().enumerate().map(|(index, record)| {
            let Record { at, device, title, way, items } = record;
            // A clock set back makes it the future; that's now too.
            let when = ago(SystemTime::now().duration_since(*at).unwrap_or_default());
            let (sign, whom) = match way {
                Way::Sent => ("arrow-up", format!("To {device}, {when}")),
                Way::Received => ("arrow-down", format!("From {device}, {when}")),
            };
            let show = items.first().cloned().map(|item| {
                small(("show", index), "Show")
                    .on_click(move |_: &ClickEvent, _, cx| {
                        // Moved or deleted since: where it was is the next best thing.
                        let there = item.ancestors().find(|place| place.exists());
                        cx.reveal_path(there.unwrap_or(&item));
                    })
                    .into_any_element()
            });
            row(Some(sign), title.clone(), Some(whom), show, window, cx)
        });
        group(rows, window, cx).into_any_element()
    }

    fn settings(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let hub = self.hub.read(cx);
        let folder = hub.folder().map(|folder| from_home(&folder));
        let at_login = shell::starts_at_login(cx);
        let general = [
            row(
                None,
                "Name".to_owned(),
                Some("What others see. It is this computer's own name.".to_owned()),
                Some(quiet(hub.my_name().to_owned(), cx).into_any_element()),
                window,
                cx,
            ),
            row(
                None,
                "Save to".to_owned(),
                folder,
                Some(
                    small("folder", "Change…")
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_folder(cx)))
                        .into_any_element(),
                ),
                window,
                cx,
            ),
            row(
                None,
                "Open from anywhere".to_owned(),
                None,
                Some(quiet(shell::SHORTCUT_SHOWN, cx).into_any_element()),
                window,
                cx,
            ),
            row(
                None,
                "Start at login".to_owned(),
                None,
                Some(
                    Switch::new("at-login")
                        .accessibility_label("Start at login")
                        .checked(at_login)
                        .on_change(|on, _, window, cx| shell::start_at_login(on, window, cx))
                        .into_any_element(),
                ),
                window,
                cx,
            ),
        ];
        let paired: Vec<_> = hub
            .paired
            .iter()
            .enumerate()
            .map(|(index, (id, name))| {
                let there = hub.near.iter().any(|device| device.id == *id);
                let id = *id;
                let forget = small(("forget", index), "Forget")
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.forget(id, cx)));
                let state = if there { "Nearby" } else { "Not here now" };
                row(None, name.clone(), Some(state.to_owned()), Some(forget.into_any_element()), window, cx)
            })
            .collect();
        let looking = match &hub.adding {
            Adding::Idle => None,
            Adding::Looking => Some("Looking…".to_owned()),
            Adding::Failed(why) => Some(sentence(why)),
        };
        let add = small("add", "Add").on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.add(window, cx)));
        let field = div()
            .py(Space::Tight.px(window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Space::Tight.px(window, cx))
                    .child(div().flex_1().child(self.address.clone()))
                    .child(add),
            )
            .children(looking.map(|words| quiet(words, cx).whitespace_normal().pt(Space::Inline.px(window, cx))));
        let mut elsewhere = vec![field];
        elsewhere.extend(hub.added().iter().enumerate().map(|(index, added)| {
            let id = added.id;
            let remove =
                small(("remove", index), "Remove").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.hub.update(cx, |hub, cx| hub.remove(&id, cx));
                }));
            row(None, added.name.clone(), Some(added.address.clone()), Some(remove.into_any_element()), window, cx)
        }));
        div()
            .flex()
            .flex_col()
            .gap(Space::Group.px(window, cx))
            .child(group(general, window, cx))
            .child(titled(
                "Elsewhere: computers this network can't show, over a VPN for one",
                group(elsewhere, window, cx),
                window,
                cx,
            ))
            .when(!paired.is_empty(), |page| {
                page.child(titled(
                    "Paired: these can send to you without asking",
                    group(paired, window, cx),
                    window,
                    cx,
                ))
            })
            .into_any_element()
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address.read(cx).text().to_owned();
        self.address.update(cx, |field, cx| field.set_text("", window, cx));
        self.hub.update(cx, |hub, cx| hub.add(address, cx));
    }

    fn forget(&mut self, id: DeviceId, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.forget(&id, cx));
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let options =
            PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Save here".into()) };
        let picked = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(folders))) = picked.await
                && let Some(folder) = folders.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.hub.update(cx, |hub, cx| hub.set_folder(folder, cx)));
            }
        })
        .detach();
    }
}

/// `~/Downloads`, as people know it.
fn from_home(folder: &Path) -> String {
    let short = std::env::home_dir().and_then(|home| Some(Path::new("~").join(folder.strip_prefix(home).ok()?)));
    short.as_deref().unwrap_or(folder).display().to_string()
}

fn small(id: impl Into<ElementId>, label: &'static str) -> Button {
    Button::new(id).variant(ButtonVariant::Secondary).size(ControlSize::Medium).label(label).accessibility_label(label)
}

fn titled(title: &'static str, group: Div, window: &Window, cx: &App) -> Div {
    let (gap, side) = (Space::Tight.px(window, cx), Space::Related.px(window, cx));
    div().flex().flex_col().gap(gap).child(quiet(title, cx).px(side)).child(group)
}

/// Rows on one rounded surface, a hairline between them.
fn group(rows: impl IntoIterator<Item = Div>, window: &Window, cx: &App) -> Div {
    let theme = cx.theme();
    let line = theme.colors.border;
    div().flex_none().px(Space::Related.px(window, cx)).rounded(theme.radius.lg).bg(theme.colors.accent).children(
        rows.into_iter()
            .enumerate()
            .map(move |(index, row)| if index == 0 { row } else { row.border_t_1().border_color(line) }),
    )
}

fn row(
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
                .children(about.map(|about| quiet(about, cx))),
        )
        .children(end)
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.sidebar(window, cx);
        let content = match self.page {
            Page::Devices => self.devices.clone().into_any_element(),
            Page::History => scrolled("history", self.history(window, cx), window, cx),
            Page::Settings => scrolled("settings", self.settings(window, cx), window, cx),
        };
        let title = PAGES.iter().find(|(page, ..)| *page == self.page).map_or("", |(_, name, _)| name);
        let can_clear = self.page == Page::History && !self.hub.read(cx).history.is_empty();
        let clear = can_clear.then(|| {
            small("clear", "Clear").on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.hub.update(cx, |hub, cx| hub.clear_history(cx));
            }))
        });
        let theme = cx.theme();
        div().size_full().flex().text_color(theme.colors.foreground).child(sidebar).child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .bg(theme.colors.background)
                .child(
                    div()
                        .id("bar")
                        .flex_none()
                        .h(px(BAR_HEIGHT))
                        .px(Space::Group.px(window, cx))
                        .flex()
                        .items_center()
                        .justify_between()
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                        .child(div().text_size(theme.text.title.size).font_weight(theme.text.title.weight).child(title))
                        .children(clear),
                )
                .child(div().flex_1().min_h_0().child(content)),
        )
    }
}

fn scrolled(id: &'static str, content: AnyElement, window: &Window, cx: &App) -> AnyElement {
    let side = Space::Group.px(window, cx);
    div().id(id).size_full().overflow_y_scroll().px(side).pb(side).child(content).into_any_element()
}
