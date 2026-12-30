//! What there is to set, and nothing that could be decided for the person.

use std::path::Path;

use para_send_core::Accepts;
use parallax::{
    gpui::{PathPromptOptions, Role, linear_color_stop, linear_gradient},
    prelude::*,
    widgets::{
        SegmentItem, SegmentedControl, Select, SelectEvent, SelectItem, SelectState, Space, Tooltip,
        text_field::{TextField, TextFieldEvent},
    },
};
use rust_i18n::t;

use crate::{
    devices::{aside, quiet},
    hub::{Adding, Hub, Settings},
    shell,
    theme::{self, Brightness, Colour},
    window::{group, row, small},
    words::LANGUAGES,
};

const ACCEPTS: [(Accepts, &str, &str); 3] = [
    (Accepts::Nobody, "set.nobody", "set.accept_nobody"),
    (Accepts::Paired, "set.of_paired", "set.accept_paired"),
    (Accepts::Everyone, "set.everyone", "set.accept_everyone"),
];
const BRIGHTNESSES: [(Brightness, &str); 3] =
    [(Brightness::System, "set.system"), (Brightness::Light, "set.light"), (Brightness::Dark, "set.dark")];
const FIELD_WIDTH: f32 = 190.;

pub struct SettingsPage {
    hub: Entity<Hub>,
    name: Entity<TextField>,
    address: Entity<TextField>,
    language: Entity<SelectState>,
    _hub: Subscription,
}

impl SettingsPage {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| TextField::new("name", cx).label(t!("set.name")));
        let my_name = hub.read(cx).my_name();
        name.update(cx, |field, cx| field.set_text(&my_name, window, cx));
        cx.subscribe_in(&name, window, |this, field, event: &TextFieldEvent, window, cx| {
            if matches!(event, TextFieldEvent::Submit | TextFieldEvent::Blur) {
                let name = field.read(cx).text().to_owned();
                this.hub.update(cx, |hub, cx| hub.rename(&name, cx));
                let name = this.hub.read(cx).my_name();
                field.update(cx, |field, cx| field.set_text(&name, window, cx));
            }
        })
        .detach();
        let address = cx
            .new(|cx| TextField::new("address", cx).label(t!("set.address_of")).placeholder(t!("set.address_example")));
        cx.subscribe_in(&address, window, |this, _, event: &TextFieldEvent, window, cx| {
            if matches!(event, TextFieldEvent::Submit) {
                this.add(window, cx);
            }
        })
        .detach();
        // The system's first, then each by its own name.
        let chosen = hub.read(cx).settings().language.as_deref();
        let chosen = LANGUAGES.iter().position(|(tag, _)| Some(*tag) == chosen).map_or(0, |index| index + 1);
        let languages = [SelectItem::new(t!("set.system"))]
            .into_iter()
            .chain(LANGUAGES.map(|(tag, name)| SelectItem::new(name).value(tag)))
            .collect();
        let language = cx.new(|cx| SelectState::new(languages, Some(chosen), cx));
        cx.subscribe(&language, |this, _, event: &SelectEvent, cx| {
            if let SelectEvent::Change(chosen) = event {
                let tag = chosen.and_then(|index| index.checked_sub(1)).map(|index| LANGUAGES[index].0.to_owned());
                this.set(|settings| settings.language.clone_from(&tag), cx);
                // Later: it makes this page anew.
                cx.defer(move |cx| shell::speak(tag.as_deref(), cx));
            }
        })
        .detach();
        Self { _hub: cx.observe(&hub, |_, _, cx| cx.notify()), hub, name, address, language }
    }

    fn set(&self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.change(change, cx));
    }

    fn dress(&self, change: impl FnOnce(&mut theme::Taste), cx: &mut Context<Self>) {
        self.set(|settings| change(&mut settings.taste), cx);
        theme::set_taste(self.hub.read(cx).settings().taste, cx);
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address.read(cx).text().to_owned();
        self.address.update(cx, |field, cx| field.set_text("", window, cx));
        self.hub.update(cx, |hub, cx| hub.add(address, cx));
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let prompt = Some(t!("set.save_here").into());
        let picked =
            cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(folders))) = picked.await
                && let Some(folder) = folders.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.set(|settings| settings.folder = Some(folder), cx));
            }
        })
        .detach();
    }

    fn receiving(&self, window: &Window, cx: &Context<Self>) -> [Div; 5] {
        let hub = self.hub.read(cx);
        let settings = hub.settings();
        let accepts = ACCEPTS.iter().position(|(accepts, ..)| *accepts == settings.accepts).unwrap_or_default();
        let addresses = Some(hub.my_addresses()).filter(|addresses| !addresses.is_empty());
        let line = |title: &str, about: Option<String>, end: AnyElement| {
            row(None, t!(title).into_owned(), about, Some(end), window, cx)
        };
        [
            line(
                "set.name",
                Some(t!("set.name_about").into_owned()),
                div().w(px(FIELD_WIDTH)).child(self.name.clone()).into_any_element(),
            ),
            line(
                "set.address",
                Some(t!("set.address_about").into_owned()),
                quiet(addresses.unwrap_or_else(|| t!("set.no_network").into_owned()), cx).into_any_element(),
            ),
            line(
                "set.save_to",
                hub.folder().map(|folder| from_home(&folder)),
                small("folder", "set.change")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.choose_folder(cx)))
                    .into_any_element(),
            ),
            line(
                "set.accept",
                Some(t!(ACCEPTS[accepts].2).into_owned()),
                SegmentedControl::new("accepts")
                    .accessibility_label(t!("set.accept"))
                    .segments(ACCEPTS.map(|(_, name, _)| SegmentItem::new(t!(name))))
                    .selected(accepts)
                    .on_change(cx.processor(|this, index: usize, _, cx| {
                        this.set(|settings| settings.accepts = ACCEPTS[index].0, cx);
                    }))
                    .into_any_element(),
            ),
            line(
                "set.keep_history",
                None,
                self.toggle(
                    "set.keep_history",
                    !settings.forgets_history,
                    |settings, on| settings.forgets_history = !on,
                    cx,
                ),
            ),
        ]
    }

    fn toggle(
        &self,
        name: &'static str,
        is_on: bool,
        change: fn(&mut Settings, bool),
        cx: &Context<Self>,
    ) -> AnyElement {
        let page = cx.entity();
        Switch::new(name)
            .accessibility_label(t!(name))
            .checked(is_on)
            .on_change(move |on, _, _, cx| page.update(cx, |page, cx| page.set(|settings| change(settings, on), cx)))
            .into_any_element()
    }

    fn app(&self, window: &Window, cx: &Context<Self>) -> [Div; 6] {
        let settings = self.hub.read(cx).settings();
        let brightness = BRIGHTNESSES.iter().position(|(brightness, _)| *brightness == settings.taste.brightness);
        let line = |title: &str, end: AnyElement| row(None, t!(title).into_owned(), None, Some(end), window, cx);
        [
            line(
                "set.look",
                SegmentedControl::new("brightness")
                    .accessibility_label(t!("set.look"))
                    .segments(BRIGHTNESSES.map(|(_, name)| SegmentItem::new(t!(name))))
                    .selected(brightness)
                    .on_change(cx.processor(|this, index: usize, _, cx| {
                        this.dress(|taste| taste.brightness = BRIGHTNESSES[index].0, cx);
                    }))
                    .into_any_element(),
            ),
            line("set.colour", self.colours(settings.taste.colour, cx).into_any_element()),
            line(
                "set.language",
                div()
                    .w(px(130.))
                    .child(Select::new("language", &self.language).label(t!("set.language")))
                    .into_any_element(),
            ),
            line("set.shortcut", quiet(shell::SHORTCUT_SHOWN, cx).into_any_element()),
            line(
                "set.at_login",
                Switch::new("at-login")
                    .accessibility_label(t!("set.at_login"))
                    .checked(shell::starts_at_login(cx))
                    .on_change(|on, _, window, cx| shell::start_at_login(on, window, cx))
                    .into_any_element(),
            ),
            line(
                "set.stay",
                self.toggle("set.stay", !settings.ends_with_window, |settings, on| settings.ends_with_window = !on, cx),
            ),
        ]
    }

    fn colours(&self, chosen: Colour, cx: &Context<Self>) -> impl IntoElement + use<> {
        let colors = cx.theme().colors;
        let appearance = cx.theme().appearance;
        let dots = Colour::ALL.map(|(colour, name, _)| {
            let is_chosen = colour == chosen;
            let fill = |dot: Div| match colour.on(appearance) {
                Some(colour) => dot.bg(colour),
                // Whatever the system has.
                None => {
                    let end = |colour: Colour| colour.on(Appearance::Light).unwrap_or(colors.primary);
                    dot.bg(linear_gradient(
                        135.,
                        linear_color_stop(end(Colour::Blue), 0.2),
                        linear_color_stop(end(Colour::Pink), 0.8),
                    ))
                }
            };
            Tooltip::new(SharedString::from(format!("{name}-tip")), t!(name)).trigger(
                div()
                    .id(name)
                    .size(px(22.))
                    .p(px(2.))
                    .rounded_full()
                    .border_2()
                    .border_color(colors.foreground.opacity(if is_chosen { 0.7 } else { 0. }))
                    .role(Role::RadioButton)
                    .aria_label(t!(name))
                    .aria_selected(is_chosen)
                    .tab_index(0)
                    .focus_visible(move |style| style.border_color(colors.ring))
                    .on_click(cx.listener(move |this, _, _, cx| this.dress(|taste| taste.colour = colour, cx)))
                    .child(fill(div().size_full().rounded_full())),
            )
        });
        div().flex().gap(px(2.)).id("colours").role(Role::RadioGroup).aria_label(t!("set.colour")).children(dots)
    }

    fn elsewhere(&self, window: &Window, cx: &Context<Self>) -> Vec<Div> {
        let hub = self.hub.read(cx);
        let looking = match &hub.adding {
            Adding::Idle => None,
            Adding::Looking => Some(t!("set.looking").into_owned()),
            Adding::Failed(why) => Some(why.clone()),
        };
        let field = div()
            .py(Space::Tight.px(window, cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(Space::Tight.px(window, cx))
                    .child(div().flex_1().child(self.address.clone()))
                    .child(
                        small("add", "set.add")
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.add(window, cx))),
                    ),
            )
            .children(looking.map(|words| aside(words, cx).pt(Space::Inline.px(window, cx))));
        let added = hub.settings().added.iter().enumerate().map(|(index, added)| {
            let id = added.id;
            let remove =
                small(("remove", index), "set.remove").on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set(|settings| settings.added.retain(|added| added.id != id), cx);
                }));
            row(None, added.name.clone(), Some(added.address.clone()), Some(remove.into_any_element()), window, cx)
        });
        [field].into_iter().chain(added).collect()
    }

    fn paired(&self, window: &Window, cx: &Context<Self>) -> Vec<Div> {
        let hub = self.hub.read(cx);
        let paired = hub.paired.iter().enumerate().map(|(index, (id, name))| {
            let id = *id;
            let state = if hub.near.iter().any(|device| device.id == id) { "set.nearby" } else { "set.away" };
            let forget = small(("forget", index), "set.forget").on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| this.hub.update(cx, |hub, cx| hub.forget(&id, cx))),
            );
            row(None, name.clone(), Some(t!(state).into_owned()), Some(forget.into_any_element()), window, cx)
        });
        paired.collect()
    }
}

/// `~/Downloads`, as people know it.
fn from_home(folder: &Path) -> String {
    let short = std::env::home_dir().and_then(|home| Some(Path::new("~").join(folder.strip_prefix(home).ok()?)));
    short.as_deref().unwrap_or(folder).display().to_string()
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (gap, side) = (Space::Tight.px(window, cx), Space::Related.px(window, cx));
        let groups = [
            ("set.receiving", Vec::from(self.receiving(window, cx))),
            ("set.paired", self.paired(window, cx)),
            ("set.elsewhere", self.elsewhere(window, cx)),
            ("set.app", Vec::from(self.app(window, cx))),
        ];
        let groups = groups.into_iter().filter(|(_, rows)| !rows.is_empty()).map(|(title, rows)| {
            let title = quiet(t!(title).into_owned(), cx).px(side);
            div().flex().flex_col().gap(gap).child(title).child(group(rows, window, cx))
        });
        div()
            .flex()
            .flex_col()
            .gap(Space::Group.px(window, cx))
            .children(groups)
            .child(quiet(concat!("Para Send ", env!("CARGO_PKG_VERSION")), cx).text_center())
    }
}
