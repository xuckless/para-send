//! The devices nearby, and one place under them for whatever is going on: how to begin, what is in hand, or a question.
//! The popover and the window both show this.

use std::{path::PathBuf, thread::ThreadId};

use para_send_core::{Form, Found, bytes};
use parallax::{
    gpui::{ClipboardEntry, ClipboardKind, ExternalPaths, PathPromptOptions, Role, ScrollHandle, relative},
    icons::icon,
    prelude::*,
    widgets::{ControlSize, Space, Text, text_field::TextField},
};
use parallax_style::transition::{Props, TransitionExt as _};
use rust_i18n::t;

use crate::{
    device,
    hub::{About, Ask, Errand, Hub, Job, JobState},
};

actions!(
    para_send,
    [
        Paste,
        /// The shell opens the window where that is done.
        AddByAddress
    ]
);

/// Two of these fill the popover.
const DEVICE: (f32, f32) = (140., 142.);
/// Every state of the place under the devices fits in this, so nothing moves when it changes.
const DESK: (f32, f32) = (280., 112.);
/// What fits on it over the buttons, of a text that is being written.
const LINES: usize = if cfg!(target_os = "linux") { 3 } else { 2 };

pub fn bind_keys(cx: &mut App) {
    let paste = if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-v" };
    cx.bind_keys([KeyBinding::new(paste, Paste, Some("Devices"))]);
}

pub struct Devices {
    hub: Entity<Hub>,
    hand: Hand,
    text: Entity<TextField>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _hub: Subscription,
}

/// What the person is about to send.
#[derive(PartialEq)]
enum Hand {
    Empty,
    Writing,
    /// Waiting for a device to be chosen, or for another one.
    Holding {
        errand: Errand,
        sent: usize,
    },
}

/// How to begin without dropping anything.
#[derive(Clone, Copy)]
enum Way {
    Files,
    Folder,
    Write,
    Paste,
}

const WAYS: [(Way, &str, &str); 4] = [
    (Way::Files, "desk.files", "file"),
    (Way::Folder, "desk.folder", "folder"),
    (Way::Write, "desk.text", "type"),
    (Way::Paste, "desk.paste", "clipboard"),
];

/// What the one button on a device does now.
#[derive(Clone, Copy)]
enum Offer {
    Pair,
    Stop,
    TryAgain,
    Show,
    Dismiss,
}

impl Offer {
    fn for_device(there: bool, pairing: Option<&'static str>, job: Option<&Job>) -> Option<(Self, &'static str)> {
        match job.map(|job| (&job.state, &job.errand)) {
            None if there => pairing.map(|label| (Self::Pair, label)),
            Some((JobState::Waiting | JobState::Moving { .. }, _)) => Some((Self::Stop, "card.stop")),
            Some((JobState::Failed(_), Some(_))) if there => Some((Self::TryAgain, "card.try_again")),
            Some((JobState::Failed(_), _)) => Some((Self::Dismiss, "card.dismiss")),
            Some((JobState::Done { items, .. }, _)) if !items.is_empty() => Some((Self::Show, "card.show")),
            _ => None,
        }
    }
}

impl Devices {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            hand: Hand::Empty,
            text: cx.new(|cx| TextField::new("text", cx).label(t!("desk.write")).multi_line(LINES, Some(LINES), None)),
            focus,
            scroll: ScrollHandle::new(),
            _hub: cx.observe(&hub, |_, _, cx| cx.notify()),
            hub,
        }
    }

    fn hold(&mut self, errand: Errand, cx: &mut Context<Self>) {
        self.hand = Hand::Holding { errand, sent: 0 };
        cx.notify();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_clipboard(ClipboardKind::Standard) else { return };
        // Files before their names as text, a picture before its address.
        let files = item.entries.iter().find_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().to_vec()),
            ClipboardEntry::Image(image) => save_picture(&image.bytes, image.format.mime_type()),
            ClipboardEntry::String(_) => None,
        });
        let text = || item.text().filter(|text| !text.trim().is_empty()).map(Errand::Text);
        if let Some(errand) = files.map(Errand::Files).or_else(text) {
            self.hold(errand, cx);
        }
    }

    /// Sends what is in hand, or asks for files when nothing is.
    fn choose(&mut self, device: Found, cx: &mut Context<Self>) {
        if self.hand == Hand::Writing {
            let text = self.text.read(cx).text().to_owned();
            if text.trim().is_empty() {
                return;
            }
            self.hold(Errand::Text(text), cx);
        }
        // With more than one here, it may be for them too.
        let is_kept = self.hub.read(cx).near.len() > 1;
        match &mut self.hand {
            Hand::Holding { errand, sent } => {
                let errand = errand.clone();
                *sent += 1;
                if !is_kept {
                    self.hand = Hand::Empty;
                }
                self.run(errand, device, cx);
            }
            _ => {
                // Not every system can offer files and folders at once.
                let folders = cx.can_select_mixed_files_and_dirs();
                self.pick(true, folders, cx, move |this, paths, cx| this.run(Errand::Files(paths), device, cx));
            }
        }
    }

    fn pick(
        &self,
        files: bool,
        directories: bool,
        cx: &Context<Self>,
        then: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Context<Self>) + 'static,
    ) {
        let prompt = Some(t!("send").into());
        let picked = cx.prompt_for_paths(PathPromptOptions { files, directories, multiple: true, prompt });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| then(this, paths, cx));
            }
        })
        .detach();
    }

    fn begin(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        match way {
            Way::Files => self.pick(true, false, cx, |this, paths, cx| this.hold(Errand::Files(paths), cx)),
            Way::Folder => self.pick(false, true, cx, |this, paths, cx| this.hold(Errand::Files(paths), cx)),
            Way::Paste => self.paste(&Paste, window, cx),
            Way::Write => {
                self.text.update(cx, |field, cx| {
                    field.set_placeholder(t!("desk.write"), cx);
                    field.set_text("", window, cx);
                    field.focus(window, cx);
                });
                self.hand = Hand::Writing;
                cx.notify();
            }
        }
    }

    fn let_go(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hand = Hand::Empty;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn run(&mut self, errand: Errand, device: Found, cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| hub.run(errand, device, cx));
        cx.notify();
    }

    fn take_up(&mut self, offer: Offer, device: Found, cx: &mut Context<Self>) {
        let job = self.hub.read(cx).job_of(&device.id);
        match (offer, job) {
            (Offer::Pair, _) => self.run(Errand::Pair, device, cx),
            (Offer::Stop, Some(job)) => {
                let id = job.id;
                self.hub.update(cx, |hub, cx| hub.stop(id, cx));
            }
            (Offer::TryAgain, Some(Job { errand: Some(errand), .. })) => self.run(errand.clone(), device, cx),
            (Offer::Show, Some(Job { state: JobState::Done { items, .. }, .. })) => {
                if let Some(item) = items.first() {
                    cx.reveal_path(item);
                }
            }
            (Offer::Dismiss, Some(job)) => {
                let id = job.id;
                self.hub.update(cx, |hub, cx| hub.dismiss(id, cx));
            }
            // It ended between the drawing and the press.
            _ => {}
        }
    }

    fn device(&self, device: Found, there: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let hub = self.hub.read(cx);
        let job = hub.job_of(&device.id);
        // LocalSend has no code to compare, so what is offered there is only what it does here.
        let pairing = if hub.is_by_localsend(&device.id) { "card.always" } else { "card.pair" };
        let offer = Offer::for_device(there, (!hub.paired.contains_key(&device.id)).then_some(pairing), job);
        let status = match job {
            Some(job) => device::status(job),
            None => device::about(&device),
        };
        let drawing = device::draw(device.form, job, cx).into_any_element();
        let (colors, radius) = (cx.theme().colors, cx.theme().radius);
        let (id, name) = (device.id.to_string(), device.name.clone());
        let (on_click, on_drop, on_offer) = (device.clone(), device.clone(), device);
        let target = div()
            .id(SharedString::from(id.clone()))
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .rounded(radius.md)
            .role(Role::Button)
            .aria_label(t!("card.send_to", name = name, status = status))
            .when(there, |target| {
                target
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(colors.muted))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(on_click.clone(), cx)))
            })
            .child(drawing)
            .child(
                div()
                    .mt(Space::Tight.px(window, cx))
                    .max_w_full()
                    .truncate()
                    .text_size(cx.theme().text.body.size)
                    .child(name.clone()),
            )
            .when(!status.is_empty(), |target| {
                target.child(
                    div()
                        .max_w_full()
                        .text_center()
                        .line_clamp(2)
                        .text_size(cx.theme().text.body_small.size)
                        .text_color(colors.muted_foreground)
                        .child(status),
                )
            });
        let group = SharedString::from(format!("{id}-card"));
        div()
            .debug_selector(|| format!("device {name}"))
            .id(group)
            .w(px(DEVICE.0))
            .h(px(DEVICE.1))
            .pt(Space::Related.px(window, cx))
            .px(Space::Tight.px(window, cx))
            .flex()
            .flex_col()
            .items_center()
            .rounded(radius.lg)
            .border_1()
            .border_color(colors.primary.opacity(0.))
            .when(!there, |card| card.opacity(0.5))
            .when(there, |card| {
                card.hover(move |style| style.bg(colors.accent))
                    .drag_over::<ExternalPaths>(move |style, _, _, _| {
                        style.bg(colors.primary.opacity(0.14)).border_color(colors.primary)
                    })
                    .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                        // The popover behind takes what misses the devices.
                        cx.stop_propagation();
                        this.run(Errand::Files(paths.paths().to_vec()), on_drop.clone(), cx);
                    }))
            })
            .child(target)
            .children(offer.map(|(offer, label)| {
                let label = t!(label);
                div()
                    .debug_selector(|| format!("offer {name}"))
                    .id(SharedString::from(format!("{id}-offer")))
                    .mt(Space::Inline.px(window, cx))
                    .px(Space::Tight.px(window, cx))
                    .rounded(radius.sm)
                    .role(Role::Button)
                    .aria_label(format!("{label}: {name}"))
                    .tab_index(0)
                    .focus_visible(move |style| style.bg(colors.muted))
                    .text_size(cx.theme().text.body_small.size)
                    .text_color(colors.primary)
                    .active(|style| style.opacity(0.6))
                    .on_click(cx.listener(move |this, _, _, cx| this.take_up(offer, on_offer.clone(), cx)))
                    .child(label.into_owned())
            }))
            .when(there, |card| card.opacity(1.))
            .transition(Props::COLORS | Props::OPACITY, cx.theme().motion.hover.clone())
            // It comes up as it is found, once.
            .starting_style(|style| style.opacity(0.))
            .into_any_element()
    }

    fn devices(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let hub = self.hub.read(cx);
        let mut there = hub.near.clone();
        there.sort_by_key(|device| (!hub.paired.contains_key(&device.id), device.name.to_lowercase(), device.id));
        // One that left while something was under way stays until that is over and seen.
        let mut gone: Vec<Found> = Vec::new();
        for job in &hub.jobs {
            if !there.iter().chain(&gone).any(|device| device.id == job.device.id) {
                gone.push(job.device.clone());
            }
        }
        if there.is_empty() && gone.is_empty() {
            return self.nobody(window, cx).into_any_element();
        }
        let all = there.into_iter().map(|device| (device, true)).chain(gone.into_iter().map(|device| (device, false)));
        let all: Vec<_> = all.collect();
        let cards: Vec<_> = all.into_iter().map(|(device, there)| self.device(device, there, window, cx)).collect();
        div().flex().flex_wrap().justify_center().children(cards).into_any_element()
    }

    /// Nobody else is here, or nothing works.
    fn nobody(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let trouble = self.hub.read(cx).trouble();
        let (title, detail) = match trouble {
            Some(why) => (t!("nobody.trouble"), why.to_owned()),
            None if cfg!(target_os = "macos") => (t!("nobody.title"), t!("nobody.about_mac").into_owned()),
            None => (t!("nobody.title"), t!("nobody.about").into_owned()),
        };
        let link = |id: &'static str| {
            let colors = cx.theme().colors;
            div()
                .id(id)
                .px(Space::Tight.px(window, cx))
                .rounded(cx.theme().radius.sm)
                .role(Role::Button)
                .aria_label(t!(id))
                .tab_index(0)
                .focus_visible(move |style| style.bg(colors.muted))
                .active(|style| style.opacity(0.6))
                .text_size(cx.theme().text.body_small.size)
                .text_color(colors.primary)
                .child(t!(id).into_owned())
        };
        div()
            .flex()
            .flex_col()
            .items_center()
            .text_center()
            .gap(Space::Tight.px(window, cx))
            .px(Space::Related.px(window, cx))
            .child(div().opacity(0.4).child(device::draw(Form::Laptop, None, cx)))
            .child(Text::body(title.into_owned()))
            .child(aside(detail, cx).max_w(px(320.)))
            .when(trouble.is_none(), |nobody| {
                nobody.child(
                    div()
                        .flex()
                        .child(link("look_again").on_click(cx.listener(|this, _, _, cx| {
                            this.hub.update(cx, |hub, cx| hub.look_again(cx));
                        })))
                        .child(
                            link("by_address")
                                .on_click(|_, window, cx| window.dispatch_action(Box::new(AddByAddress), cx)),
                        ),
                )
            })
    }

    /// The place under the devices.
    fn desk(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let desk = div()
            .id("desk")
            .flex_none()
            .w(px(DESK.0))
            .h(px(DESK.1))
            .mx_auto()
            .mb(Space::Related.px(window, cx))
            .p(Space::Related.px(window, cx))
            .flex()
            .flex_col()
            .rounded(theme.radius.lg)
            .bg(theme.colors.accent);
        match (self.hub.read(cx).asks.front(), &self.hand) {
            (Some(ask), _) => self.question(desk, ask, window, cx),
            (None, Hand::Holding { errand, sent }) => self.holding(desk, errand, *sent, window, cx),
            (None, Hand::Writing) => {
                desk.gap(Space::Tight.px(window, cx)).child(div().flex_1().min_h_0().child(self.text.clone())).child(
                    div()
                        .flex()
                        .items_center()
                        .child(quiet(t!("desk.choose").into_owned(), cx).flex_1())
                        .child(self.end("cancel", cx)),
                )
            }
            (None, Hand::Empty) if let Some((id, device, why)) = self.failure(cx) => {
                let dismiss = Button::new("dismiss")
                    .variant(ButtonVariant::Ghost)
                    .size(ControlSize::Small)
                    .accessibility_label(t!("card.dismiss"))
                    .icon(icon("x").size(px(13.)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.hub.update(cx, |hub, cx| hub.dismiss(id, cx));
                    }));
                let title = div().flex().items_center().child(quiet(device, cx).flex_1().min_w_0()).child(dismiss);
                desk.child(title)
                    .child(div().text_size(theme.text.body.size).line_height(relative(1.3)).line_clamp(4).child(why))
            }
            (None, Hand::Empty) => desk
                .child(div().flex().gap(Space::Tight.px(window, cx)).children(WAYS.map(|way| self.way(way, cx))))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(quiet(t!("desk.drop").into_owned(), cx)),
                ),
        }
    }

    fn way(&self, (way, name, sign): (Way, &'static str, &'static str), cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let colors = theme.colors;
        div()
            .debug_selector(|| name.to_owned())
            .id(name)
            .flex_1()
            .h(px(58.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .rounded(theme.radius.md)
            .bg(colors.secondary)
            .role(Role::Button)
            .aria_label(t!(name))
            .tab_index(0)
            .hover(move |style| style.bg(colors.secondary_hover))
            .active(move |style| style.bg(colors.secondary_active))
            .border_1()
            .border_color(colors.ring.opacity(0.))
            .focus_visible(move |style| style.border_color(colors.ring))
            .on_click(cx.listener(move |this, _, window, cx| this.begin(way, window, cx)))
            .child(icon(sign).size(px(18.)).color(colors.primary))
            .child(div().text_size(theme.text.body_small.size).child(t!(name).into_owned()))
            .transition(Props::COLORS, theme.motion.hover.clone())
    }

    /// Puts down what is in hand.
    fn end(&self, label: &'static str, cx: &Context<Self>) -> Button {
        Button::new("let-go")
            .variant(ButtonVariant::Secondary)
            .label(t!(label))
            .accessibility_label(t!(label))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.let_go(window, cx)))
    }

    /// What went wrong last, if that is still to be read.
    fn failure(&self, cx: &App) -> Option<(ThreadId, String, String)> {
        self.hub.read(cx).jobs.iter().rev().find_map(|job| match &job.state {
            JobState::Failed(why) => {
                Some((job.id, format!("{}: {}", job.device.name, device::status(job)), why.clone()))
            }
            _ => None,
        })
    }

    fn holding(
        &self,
        desk: Stateful<Div>,
        errand: &Errand,
        sent: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let sign = if matches!(errand, Errand::Text(_)) { "type" } else { "files" };
        let (then, end) = match sent {
            0 => (t!("desk.choose"), "cancel"),
            _ => (t!("desk.choose_more", count = sent), "done"),
        };
        desk.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .gap(Space::Related.px(window, cx))
                .child(icon(sign).size(px(20.)).color(cx.theme().colors.primary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(cx.theme().text.body.size).child(errand.title()))
                        .child(quiet(then.into_owned(), cx)),
                ),
        )
        .child(self.end(end, cx).w_full())
    }

    fn question(&self, desk: Stateful<Div>, ask: &Ask, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let Ask { id, peer, about, .. } = ask;
        let (id, name, text) = (*id, &peer.name, &cx.theme().text);
        let line = |words: String| div().text_size(text.body.size).line_clamp(2).child(words);
        let (question, detail, no, yes) = match about {
            About::SameCode(code) => (
                t!("ask.code", name = name).into_owned(),
                div().text_size(text.display.size).child(format!("{} {}", &code[..3], &code[3..])),
                "no",
                "card.pair",
            ),
            About::Files { title, size } => (
                t!("ask.files", name = name).into_owned(),
                line(format!("{title}, {}", bytes(*size))),
                "decline",
                "accept",
            ),
            About::Text(text) => (t!("ask.text", name = name).into_owned(), line(text.clone()), "decline", "copy"),
        };
        let answer = |key: &'static str, label: &'static str, yes: bool, variant| {
            choice(key, label, variant).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.hub.update(cx, |hub, cx| hub.answer(id, yes, cx));
            }))
        };
        desk.role(Role::Group)
            .aria_label(question.clone())
            .child(quiet(question, cx))
            .child(div().flex_1().min_h_0().flex().items_center().child(detail))
            .child(
                div()
                    .flex()
                    .gap(Space::Tight.px(window, cx))
                    .child(div().debug_selector(|| "choice no".to_owned()).flex_1().child(answer(
                        "no",
                        no,
                        false,
                        ButtonVariant::Secondary,
                    )))
                    .child(div().debug_selector(|| "choice yes".to_owned()).flex_1().child(answer(
                        "yes",
                        yes,
                        true,
                        ButtonVariant::Primary,
                    ))),
            )
    }
}

fn choice(id: &'static str, label: &'static str, variant: ButtonVariant) -> Button {
    Button::new(id).variant(variant).label(t!(label)).accessibility_label(t!(label)).w_full()
}

/// Words that explain, under or over the ones that matter, on one line.
pub fn quiet(words: impl Into<SharedString>, cx: &App) -> Div {
    aside(words, cx).truncate()
}

/// The same, on as many lines as they need.
pub fn aside(words: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div().text_size(theme.text.body_small.size).text_color(theme.colors.muted_foreground).child(words.into())
}

/// A copied picture has no file, and a device receives files. The OS clears the folder it goes in.
fn save_picture(picture: &[u8], mime: &str) -> Option<Vec<PathBuf>> {
    let extension = mime.rsplit('/').next()?.split('+').next()?;
    let folder = std::env::temp_dir().join("para-send");
    let path = folder.join(format!("{}.{extension}", t!("title.picture")));
    std::fs::create_dir_all(&folder)
        .and_then(|()| std::fs::write(&path, picture))
        .inspect_err(|error| log::error!("cannot keep the pasted picture: {error}"))
        .ok()?;
    Some(vec![path])
}

impl Render for Devices {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (devices, desk) = (self.devices(window, cx), self.desk(window, cx));
        div()
            .id("devices-view")
            .key_context("Devices")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::paste))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.hold(Errand::Files(paths.paths().to_vec()), cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("devices")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p(Space::Related.px(window, cx))
                    // In the middle while there is room, and from the top when there are more than fit.
                    .child(div().min_h_full().flex().flex_col().justify_center().child(devices)),
            )
            .child(desk)
    }
}
