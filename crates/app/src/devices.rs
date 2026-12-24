//! The devices nearby, and one place under them for whatever is going on: how to begin, what is in hand, or a question.
//! The popover and the window both show this.

use para_send_core::{Found, bytes};
use parallax::{
    gpui::{ClipboardEntry, ExternalPaths, PathPromptOptions, Role, ScrollHandle, relative},
    icons::icon,
    prelude::*,
    widgets::{Space, Text},
};
use parallax_style::transition::{Props, TransitionExt as _};

use crate::{
    device,
    hub::{About, Ask, Errand, Hub, Job, JobState},
};

actions!(para_send, [Paste]);

/// Two of these fill the popover.
const DEVICE: (f32, f32) = (140., 122.);
/// Every state of the place under the devices fits in this, so nothing moves when it changes.
const DESK: (f32, f32) = (280., 112.);

pub fn bind_keys(cx: &mut App) {
    let paste = if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-v" };
    cx.bind_keys([KeyBinding::new(paste, Paste, Some("Devices"))]);
}

pub struct Devices {
    hub: Entity<Hub>,
    /// Pasted, picked or dropped beside the devices: waiting for one to be chosen.
    in_hand: Option<Errand>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    _hub: Subscription,
}

/// What the one button on a device does now.
#[derive(Clone, Copy)]
enum Offer {
    Pair,
    Stop,
    TryAgain,
    Show,
}

impl Offer {
    fn for_device(there: bool, paired: bool, job: Option<&Job>) -> Option<(Self, &'static str)> {
        match job.map(|job| (&job.state, &job.errand)) {
            None if there && !paired => Some((Self::Pair, "Pair")),
            Some((JobState::Waiting | JobState::Moving { .. }, _)) => Some((Self::Stop, "Stop")),
            Some((JobState::Failed(_), Some(_))) if there => Some((Self::TryAgain, "Try again")),
            Some((JobState::Done { items, .. }, _)) if !items.is_empty() => Some((Self::Show, "Show")),
            _ => None,
        }
    }
}

impl Devices {
    pub fn new(hub: Entity<Hub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self { in_hand: None, focus, scroll: ScrollHandle::new(), _hub: cx.observe(&hub, |_, _, cx| cx.notify()), hub }
    }

    fn hold(&mut self, errand: Errand, cx: &mut Context<Self>) {
        self.in_hand = Some(errand);
        cx.notify();
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else { return };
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
        if let Some(errand) = self.in_hand.take() {
            return self.run(errand, device, cx);
        }
        let options = PathPromptOptions { files: true, directories: true, multiple: true, prompt: Some("Send".into()) };
        let picked = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| this.run(Errand::Files(paths), device, cx));
            }
        })
        .detach();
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
            // It ended between the drawing and the press.
            _ => {}
        }
    }

    fn device(&self, device: Found, there: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let hub = self.hub.read(cx);
        let job = hub.job_of(&device.id);
        let paired = hub.paired.contains_key(&device.id);
        let offer = Offer::for_device(there, paired, job);
        let status = match job {
            Some(job) => device::status(job),
            None => String::new(),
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
            .aria_label(format!("Send to {name}. {status}"))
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
            .when(!there, |card| card.opacity(0.5))
            .when(there, |card| {
                card.hover(move |style| style.bg(colors.accent))
                    .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(colors.muted))
                    .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                        // The popover behind takes what misses the devices.
                        cx.stop_propagation();
                        this.run(Errand::Files(paths.paths().to_vec()), on_drop.clone(), cx);
                    }))
            })
            .child(target)
            .children(offer.map(|(offer, label)| {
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
                    .child(label)
            }))
            .transition(Props::COLORS, cx.theme().motion.hover.clone())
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
            return nobody(hub.trouble(), window, cx).into_any_element();
        }
        let all = there.into_iter().map(|device| (device, true)).chain(gone.into_iter().map(|device| (device, false)));
        let all: Vec<_> = all.collect();
        let cards: Vec<_> = all.into_iter().map(|(device, there)| self.device(device, there, window, cx)).collect();
        div().flex().flex_wrap().justify_center().children(cards).into_any_element()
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
        match (self.hub.read(cx).asks.front(), &self.in_hand) {
            (Some(ask), _) => self.question(desk, ask, window, cx),
            (None, Some(errand)) => self.holding(desk, errand, window, cx),
            (None, None) if let Some((device, why)) = self.failure(cx) => {
                desk.gap(Space::Tight.px(window, cx)).child(quiet(device, cx)).child(
                    div()
                        .text_size(theme.text.body.size)
                        .line_height(relative(1.3))
                        .line_clamp(4)
                        .child(sentence(&why)),
                )
            }
            (None, None) => {
                let paste = if cfg!(target_os = "macos") { "⌘V" } else { "Ctrl+V" };
                desk.items_center()
                    .justify_center()
                    .gap(Space::Inline.px(window, cx))
                    .child(div().text_size(theme.text.body.size).child("Drop files on a device"))
                    .child(quiet(format!("or press {paste} and choose one"), cx))
            }
        }
    }

    /// What went wrong last, if that is still to be read.
    fn failure(&self, cx: &App) -> Option<(String, String)> {
        self.hub.read(cx).jobs.iter().rev().find_map(|job| match &job.state {
            JobState::Failed(why) => {
                Some((format!("{}: {}", job.device.name, device::status(job).to_lowercase()), why.clone()))
            }
            _ => None,
        })
    }

    fn holding(&self, desk: Stateful<Div>, errand: &Errand, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let kind = if matches!(errand, Errand::Text(_)) { "clipboard" } else { "files" };
        desk.child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .gap(Space::Related.px(window, cx))
                .child(icon(kind).size(px(20.)).color(cx.theme().colors.primary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().text_size(cx.theme().text.body.size).child(errand.title()))
                        .child(quiet("Choose a device to send it to", cx)),
                ),
        )
        .child(div().flex().child(choice("let-go", "Cancel", ButtonVariant::Secondary).on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.in_hand = None;
                cx.notify();
            },
        ))))
    }

    fn question(&self, desk: Stateful<Div>, ask: &Ask, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        let Ask { id, peer, about, .. } = ask;
        let (id, name, text) = (*id, &peer.name, &cx.theme().text);
        let line = |words: String| div().text_size(text.body.size).line_clamp(2).child(words);
        let (question, detail, no, yes) = match about {
            About::SameCode(code) => (
                format!("Does {name} show this code?"),
                div().text_size(text.display.size).child(format!("{} {}", &code[..3], &code[3..])),
                "No",
                "Pair",
            ),
            About::Files { title, size } => {
                (format!("{name} wants to send you"), line(format!("{title}, {}", bytes(*size))), "Decline", "Accept")
            }
            About::Text(text) => {
                (format!("{name} wants to put this on your clipboard"), line(text.clone()), "Decline", "Copy")
            }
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

/// The engine's errors are written to follow a colon.
pub fn sentence(words: &str) -> String {
    let mut letters = words.chars();
    let first = letters.next().map(|letter| letter.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", letters.as_str())
}

fn choice(id: &'static str, label: &'static str, variant: ButtonVariant) -> Button {
    Button::new(id).variant(variant).label(label).accessibility_label(label).w_full()
}

/// Words that explain, under or over the ones that matter.
pub fn quiet(words: impl Into<SharedString>, cx: &App) -> Div {
    let theme = cx.theme();
    div().truncate().text_size(theme.text.body_small.size).text_color(theme.colors.muted_foreground).child(words.into())
}

/// Nobody else is here, or nothing works.
fn nobody(trouble: Option<&str>, window: &Window, cx: &App) -> impl IntoElement {
    let (title, detail) = match trouble {
        Some(why) => ("Para Send can't start", why.to_owned()),
        None => (
            "No other computer here yet",
            "Open Para Send on the other one. Both need to be on the same network.".to_owned(),
        ),
    };
    div()
        .flex()
        .flex_col()
        .items_center()
        .text_center()
        .gap(Space::Tight.px(window, cx))
        .p(Space::Section.px(window, cx))
        .child(div().opacity(0.4).child(device::draw(para_send_core::Form::Laptop, None, cx)))
        .child(Text::body(title))
        .child(Text::muted(detail))
}

/// A copied picture has no file, and a device receives files. The OS clears the folder it goes in.
fn save_picture(picture: &[u8], mime: &str) -> Option<Vec<std::path::PathBuf>> {
    let extension = mime.rsplit('/').next()?.split('+').next()?;
    let folder = std::env::temp_dir().join("para-send");
    let path = folder.join(format!("Pasted picture.{extension}"));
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
                    .child(devices),
            )
            .child(desk)
    }
}
