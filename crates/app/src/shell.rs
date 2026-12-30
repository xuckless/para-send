//! What is there when nothing is on screen: the tray icon, the shortcut, the one running copy, and the popover they
//! open.

use std::{thread::ThreadId, time::Duration};

use para_send_core::bytes;
use parallax::{
    AppAction, OpenedBy,
    gpui::{
        self, AnyWindowHandle, AppContext as _, Bounds, Global, Menu, Point, QuitMode, TitlebarOptions, WindowBounds,
        WindowKind, point,
    },
    icons::icon,
    prelude::*,
    widgets::{ControlSize, DropdownMenu, MenuItem, i18n::Language},
};
use parallax_desktop_app_lifecycle::{self as lifecycle, SingleInstance, claim_single_instance};
use parallax_global_keyboard_shortcuts::{GlobalShortcut, register_global_shortcut};
use parallax_notifications::{self as notifications, Notification};
use parallax_tray_icon::{
    IconBounds, Tray, TrayConfig, TrayEvent, TrayImage, TrayMenuItem, popup_bounds_beside, show_tray_icon,
};
use rust_i18n::t;

use crate::{
    devices,
    history::Way,
    hub::{About, Hub, News, Place, TraySpot},
    popover::{self, Popover},
    theme,
    window::{self, MainWindow, Page},
};

const APP_ID: &str = "io.github.xuckless.parasend";
const NAME: &str = "Para Send";
const SHORTCUT: &str = "Ctrl+Alt+S";
pub const SHORTCUT_SHOWN: &str = if cfg!(target_os = "macos") { "⌃⌥S" } else { "Ctrl+Alt+S" };

actions!(para_send, [Quit]);
actions!(
    para_send,
    [
        /// Closes the window it is pressed in.
        CloseWindow
    ]
);
// What the buttons on a notification do, to the thing it is about.
actions!(para_send, [Accept, Decline, ShowReceived]);
/// RGBA and its side, drawn by `crates/icons`. A Mac takes the shape alone and colours it for its menu bar.
const ICON: (&[u8], u32) = if cfg!(target_os = "macos") {
    (include_bytes!("../assets/tray-mac.rgba"), 44)
} else {
    (include_bytes!("../assets/tray.rgba"), 64)
};

struct Shell {
    hub: Entity<Hub>,
    popover: Showing,
    main: Showing,
    /// Where the tray icon was when last clicked, perhaps before today. Linux never says. Its scale is learnt from the
    /// popover itself: only a window knows it.
    icon: Option<TraySpot>,
    starts_at_login: bool,
    /// The notification just pressed, until it is known whether that was on one of its buttons.
    pressed: Option<String>,
    _tray: Option<Tray>,
    _shortcut: Option<GlobalShortcut>,
    _only_copy: Option<SingleInstance>,
}

impl Global for Shell {}

enum Showing {
    Nothing,
    /// The OS is making the window.
    Opening,
    Window(AnyWindowHandle),
}

pub fn launch(cx: &mut App) {
    // The second copy opens the first one's window and leaves, before it touches the network or the tray.
    let only_copy = claim_single_instance(APP_ID, |_, cx| open_window(cx), cx);
    cx.spawn(async move |cx| match only_copy.await {
        Err(lifecycle::Error::AnotherCopyIsRunning) => cx.update(|cx| cx.quit()),
        Ok(claim) => cx.update(|cx| start(Some(claim), cx)),
        Err(error) => {
            log::warn!("cannot tell whether another copy is running: {error}");
            cx.update(|cx| start(None, cx));
        }
    })
    .detach();
}

fn start(only_copy: Option<SingleInstance>, cx: &mut App) {
    cx.set_app_identity(APP_ID, NAME);
    show_in_dock(false, cx);
    cx.set_quit_mode(QuitMode::Explicit);
    parallax::widgets::init(cx);
    popover::bind_keys(cx);
    devices::bind_keys(cx);
    if let Err(error) = notifications::listen(cx) {
        log::warn!("notifications can't be answered: {error}");
    }
    parallax::on_app_opened(cx, |opened, cx| match opened.by {
        OpenedBy::Notification => pressed_notification(opened.page, cx),
        _ => open_window(cx),
    });
    cx.on_action(|_: &Accept, cx| answer_notification(true, cx));
    cx.on_action(|_: &Decline, cx| answer_notification(false, cx));
    cx.on_action(|_: &ShowReceived, cx| {
        cx.global_mut::<Shell>().pressed = None;
        show_received(cx);
    });
    cx.on_action(|_: &devices::AddByAddress, cx| open_page(Page::Settings, cx));
    cx.on_action(|_: &Quit, cx| cx.quit());
    let (close, quit) = if cfg!(target_os = "macos") { ("cmd-w", "cmd-q") } else { ("ctrl-w", "ctrl-q") };
    cx.bind_keys([KeyBinding::new(close, CloseWindow, None), KeyBinding::new(quit, Quit, None)]);
    cx.on_window_closed(|cx, closed| {
        let shell = cx.global_mut::<Shell>();
        if matches!(shell.main, Showing::Window(window) if window.window_id() == closed) {
            shell.main = Showing::Nothing;
            let hub = shell.hub.clone();
            if hub.read(cx).settings().ends_with_window {
                return cx.quit();
            }
            hub.update(cx, |hub, cx| hub.forget_finished(cx));
            cx.set_global(Page::default());
            show_in_dock(false, cx);
        }
    })
    .detach();

    let hub = cx.new(|cx| {
        let mut hub = Hub::new(Place::of_this_computer(), cx);
        hub.appear();
        hub
    });
    let (is_new, icon) = (hub.read(cx).is_new, hub.read(cx).tray_spot());
    cx.subscribe(&hub, |_, news, cx| announce(news, cx)).detach();
    cx.set_global(Shell {
        hub,
        popover: Showing::Nothing,
        main: Showing::Nothing,
        icon,
        starts_at_login: false,
        pressed: None,
        _tray: None,
        _shortcut: None,
        _only_copy: only_copy,
    });

    let settings = cx.global::<Shell>().hub.read(cx).settings();
    let (taste, language) = (settings.taste, settings.language.clone());
    theme::set_taste(taste, cx);
    speak(language.as_deref(), cx);

    let tray = show_tray_icon(tray_config(), on_tray, cx);
    let shortcut = register_global_shortcut(SHORTCUT, &t!("open"), toggle, cx);
    let at_login = lifecycle::is_start_at_login(NAME, cx);
    cx.spawn(async move |cx| {
        let (tray, shortcut, at_login) = (tray.await, shortcut.await, at_login.await);
        let has_tray = tray.is_ok() && cx.background_spawn(async { is_tray_shown() }).await;
        cx.update(|cx| {
            let shell = cx.global_mut::<Shell>();
            shell._tray = tray.inspect_err(|error| log::warn!("no tray icon: {error}")).ok();
            shell._shortcut = shortcut.inspect_err(|error| log::warn!("no shortcut: {error}")).ok();
            shell.starts_at_login = at_login.unwrap_or(false);
            // Without a tray the app would be running with nothing to show for it; and the first time, nobody knows to
            // look for the icon.
            if !has_tray || is_new {
                open_window(cx);
            }
        });
    })
    .detach();
}

/// Whether the desktop shows tray icons at all. Without something that does, as on GNOME as it comes, a tray icon is
/// made without a complaint and never seen.
#[cfg(target_os = "linux")]
fn is_tray_shown() -> bool {
    const BUS: &str = "org.freedesktop.DBus";
    let answer = zbus::blocking::Connection::session().and_then(|bus| {
        bus.call_method(
            Some(BUS),
            "/org/freedesktop/DBus",
            Some(BUS),
            "NameHasOwner",
            &"org.kde.StatusNotifierWatcher",
        )?
        .body()
        .deserialize()
    });
    answer.inspect_err(|error| log::warn!("cannot tell whether tray icons are shown: {error}")).unwrap_or(false)
}
#[cfg(not(target_os = "linux"))]
fn is_tray_shown() -> bool {
    true
}

/// Everything in `language`, or the system's.
pub fn speak(language: Option<&str>, cx: &mut App) {
    Language::choose(cx, language);
    cx.set_menus([
        Menu::new(NAME).items([gpui::MenuItem::action(t!("quit"), Quit)]),
        Menu::new(t!("window")).items([gpui::MenuItem::action(t!("close"), CloseWindow)]),
    ]);
    let menu = tray_menu();
    if let Some(tray) = cx.global::<Shell>()._tray.as_ref().filter(|_| !menu.is_empty())
        && let Err(error) = tray.set_menu(&menu)
    {
        log::warn!("the tray's menu stays as it was: {error}");
    }
}

fn tray_menu() -> Vec<TrayMenuItem> {
    // A Mac would show a menu instead of telling us about the click. GNOME shows nothing but the menu.
    if cfg!(target_os = "macos") {
        Vec::new()
    } else {
        vec![
            TrayMenuItem::item("popover", t!("send_or_receive")),
            TrayMenuItem::item("window", t!("open")),
            TrayMenuItem::Separator,
            TrayMenuItem::item("quit", t!("quit")),
        ]
    }
}

fn tray_config() -> TrayConfig {
    TrayConfig {
        image: TrayImage {
            rgba: ICON.0.to_vec(),
            width: ICON.1,
            height: ICON.1,
            is_template: cfg!(target_os = "macos"),
        },
        tooltip: Some(NAME.to_owned()),
        menu: tray_menu(),
    }
}

fn on_tray(event: TrayEvent, cx: &mut App) {
    match event {
        TrayEvent::Clicked { icon, .. } => {
            if let Some(IconBounds { x, y, width, height }) = icon {
                let shell = cx.global_mut::<Shell>();
                let scale = shell.icon.map_or(if cfg!(target_os = "macos") { 2. } else { 1. }, |icon| icon.scale);
                keep_icon(TraySpot { x, y, width, height, scale }, cx);
            }
            toggle(cx);
        }
        TrayEvent::MenuItemChosen { id } => match id.as_str() {
            "quit" => cx.quit(),
            "window" => open_window(cx),
            _ => open_popover(cx),
        },
        _ => {}
    }
}

fn keep_icon(icon: TraySpot, cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    shell.icon = Some(icon);
    shell.hub.clone().update(cx, |hub, _| hub.set_tray_spot(icon));
}

fn toggle(cx: &mut App) {
    match cx.global::<Shell>().popover {
        Showing::Nothing => open_popover(cx),
        Showing::Opening => {}
        Showing::Window(_) => close_popover(cx),
    }
}

/// Closes the popover, with it everything the person has now seen the end of.
pub fn close_popover(cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    let Showing::Window(window) = std::mem::replace(&mut shell.popover, Showing::Nothing) else { return };
    let hub = shell.hub.clone();
    // Later: the popover itself may be what is asking, and a window can't be changed while it is in use.
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, _| window.remove_window());
        hub.update(cx, |hub, cx| hub.forget_finished(cx));
    });
}

fn open_popover(cx: &mut App) {
    let Some(shell) = cx.try_global::<Shell>() else { return };
    match shell.popover {
        Showing::Opening => return,
        Showing::Window(window) => {
            let _ = window.update(cx, |_, window, _| window.activate_window());
            return;
        }
        Showing::Nothing => {}
    }
    let (hub, icon, bounds) = (shell.hub.clone(), shell.icon, place(shell, cx));
    cx.global_mut::<Shell>().popover = Showing::Opening;
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: theme::HERE.background,
        app_id: Some(APP_ID.to_owned()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        let popover = cx.new(|cx| Popover::new(hub, window, cx));
        cx.new(|cx| Root::new(popover, window, cx))
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            let window = match opened {
                Ok(window) => AnyWindowHandle::from(window),
                Err(error) => {
                    cx.global_mut::<Shell>().popover = Showing::Nothing;
                    return log::error!("no popover: {error:#}");
                }
            };
            cx.global_mut::<Shell>().popover = Showing::Window(window);
            let real = window.update(cx, |_, window, _| window.scale_factor()).ok();
            // Put in the wrong place by a wrong guess, which happens once at most.
            if let (Some(icon), Some(scale)) = (icon, real)
                && icon.scale != scale
            {
                keep_icon(TraySpot { scale, ..icon }, cx);
                let _ = window.update(cx, |_, window, _| window.remove_window());
                cx.global_mut::<Shell>().popover = Showing::Nothing;
                return open_popover(cx);
            }
            ask_to_notify(window, cx);
        });
    })
    .detach();
}

/// Only a Mac has apps that run without a place among the open ones; elsewhere the windows are what is listed.
#[cfg_attr(not(target_os = "macos"), expect(unused_variables, reason = "nothing to do there"))]
fn show_in_dock(shown: bool, cx: &mut App) {
    #[cfg(target_os = "macos")]
    cx.set_activation_policy(if shown { gpui::ActivationPolicy::Regular } else { gpui::ActivationPolicy::Accessory });
}

pub fn open_page(page: Page, cx: &mut App) {
    close_popover(cx);
    cx.set_global(page);
    open_window(cx);
}

/// The main window. While it is open this is an app like any other, with a place in the Dock.
fn open_window(cx: &mut App) {
    let Some(shell) = cx.try_global::<Shell>() else { return };
    match shell.main {
        Showing::Opening => return,
        Showing::Window(window) => {
            let _ = window.update(cx, |_, window, _| window.activate_window());
            return;
        }
        Showing::Nothing => {}
    }
    let hub = shell.hub.clone();
    cx.global_mut::<Shell>().main = Showing::Opening;
    show_in_dock(true, cx);
    let of = |(width, height): (f32, f32)| size(px(width), px(height));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, of(window::SIZE), cx))),
        window_min_size: Some(of(window::MIN_SIZE)),
        titlebar: Some(TitlebarOptions {
            title: Some(NAME.into()),
            appears_transparent: cfg!(target_os = "macos"),
            traffic_light_position: Some(point(px(16.), px(16.))),
        }),
        window_background: theme::HERE.background,
        app_id: Some(APP_ID.to_owned()),
        ..Default::default()
    };
    let opened = cx.open_window(options, move |window, cx| {
        let main = cx.new(|cx| MainWindow::new(hub, window, cx));
        cx.new(|cx| Root::new(main, window, cx))
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            cx.global_mut::<Shell>().main = match opened {
                Ok(window) => {
                    ask_to_notify(window.into(), cx);
                    Showing::Window(window.into())
                }
                Err(error) => {
                    log::error!("no window: {error:#}");
                    Showing::Nothing
                }
            };
            cx.activate(true);
        });
    })
    .detach();
}

/// Beside the tray icon, or in the corner trays are in.
fn place(shell: &Shell, cx: &App) -> Bounds<Pixels> {
    let popover = size(px(popover::SIZE.0), px(popover::SIZE.1));
    let beside = shell.icon.and_then(|TraySpot { x, y, width, height, scale }| {
        popup_bounds_beside(IconBounds { x, y, width, height }, scale, popover, cx)
    });
    beside.unwrap_or_else(|| {
        let area = cx.primary_display().map(|display| display.visible_bounds()).unwrap_or_default();
        let at: Point<Pixels> = if cfg!(target_os = "windows") {
            area.bottom_right() - point(popover.width, popover.height)
        } else {
            area.top_right() - point(popover.width, px(0.))
        };
        Bounds::new(at, popover)
    })
}

fn ask_to_notify(window: AnyWindowHandle, cx: &mut App) {
    let asked = window.update(cx, |_, window, cx| notifications::ask_permission(window, cx));
    if let Ok(asked) = asked {
        cx.spawn(async move |_| {
            if let Err(error) = asked.await {
                log::warn!("cannot ask to show notifications: {error}");
            }
        })
        .detach();
    }
}

/// Tells the person what happened while the popover is closed. Open, it shows it itself.
fn announce(news: &News, cx: &mut App) {
    let shell = cx.global::<Shell>();
    let is_open = !matches!(shell.popover, Showing::Nothing)
        || matches!(shell.main, Showing::Window(window) if cx.active_window() == Some(window));
    let notification = match news {
        News::Settled(id) => return drop_later(notifications::cancel(&question(*id), cx), cx),
        // On the clipboard is nowhere to be seen, so this is always said.
        News::Copied { from } => Notification::new("copied", t!("notice.copied", name = from)),
        _ if is_open => return,
        News::Asked(id) => {
            let Some(ask) = shell.hub.read(cx).asks.iter().find(|ask| ask.id == *id) else { return };
            let name = &ask.peer.name;
            let (title, body, yes) = match &ask.about {
                // Only someone who has compared the two can say yes to this.
                About::SameCode(_) => (t!("notice.pair", name = name), t!("notice.compare").into_owned(), None),
                About::Files { title, size } => {
                    (t!("ask.files", name = name), format!("{title}, {}", bytes(*size)), Some("accept"))
                }
                About::Text(text) => (t!("ask.text", name = name), text.chars().take(200).collect(), Some("copy")),
            };
            let asked = Notification::new(question(*id), title).body(body);
            match yes {
                Some(yes) => asked
                    .button(AppAction::new(Accept).title(t!(yes)))
                    .button(AppAction::new(Decline).title(t!("decline"))),
                None => asked,
            }
        }
        News::Received { from, title } => Notification::new(RECEIVED, t!("notice.received", name = from))
            .body(title.clone())
            .button(AppAction::new(ShowReceived).title(t!("card.show"))),
        News::Failed { from, why } => Notification::new("failed", t!("notice.failed", name = from)).body(why.clone()),
    };
    let is_question = matches!(news, News::Asked(_));
    let shown = notifications::show(notification, cx);
    cx.spawn(async move |cx| {
        if let Err(error) = shown.await {
            log::warn!("cannot notify: {error}");
            // Someone is waiting, and there is no other way to say so.
            if is_question {
                cx.update(open_popover);
            }
        }
    })
    .detach();
}

const RECEIVED: &str = "received";

/// The name of the notification about a question.
fn question(id: ThreadId) -> String {
    format!("{id:?}")
}

fn drop_later(task: Task<Result<(), notifications::Error>>, cx: &App) {
    cx.spawn(async move |_| {
        if let Err(error) = task.await {
            log::debug!("a notification stays: {error}");
        }
    })
    .detach();
}

/// A press on a button comes as a press on the notification and then as the button's action. So this waits a turn, and
/// opens something only when no action has taken the press.
fn pressed_notification(name: Option<String>, cx: &mut App) {
    let Some(shell) = cx.has_global::<Shell>().then(|| cx.global_mut::<Shell>()) else { return };
    shell.pressed = Some(name.unwrap_or_default());
    cx.spawn(async move |cx| {
        cx.background_executor().timer(Duration::from_millis(50)).await;
        cx.update(|cx| match cx.global_mut::<Shell>().pressed.take().as_deref() {
            None => {}
            Some(RECEIVED) => show_received(cx),
            Some(_) => open_popover(cx),
        });
    })
    .detach();
}

fn answer_notification(yes: bool, cx: &mut App) {
    let shell = cx.global_mut::<Shell>();
    let (pressed, hub) = (shell.pressed.take(), shell.hub.clone());
    hub.update(cx, |hub, cx| {
        let asked = hub.asks.iter().map(|ask| ask.id).find(|id| pressed.as_ref() == Some(&question(*id)));
        if let Some(id) = asked {
            hub.answer(id, yes, cx);
        }
    });
}

fn show_received(cx: &mut App) {
    let history = &cx.global::<Shell>().hub.read(cx).history;
    let last = history.iter().find(|record| record.way == Way::Received).and_then(|record| record.items.first());
    if let Some(item) = last.cloned() {
        cx.reveal_path(&item);
    }
}

/// The popover's menu.
pub fn menu(cx: &App) -> impl IntoElement + use<> {
    let folder = cx.global::<Shell>().hub.read(cx).folder();
    DropdownMenu::new("more")
        .accessibility_label(t!("more"))
        .trigger(
            Button::new("more-button")
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Medium)
                .accessibility_label(t!("more"))
                .icon(icon("ellipsis")),
        )
        .items([
            MenuItem::new(t!("open")).on_select(|_, cx| open_page(Page::Devices, cx)),
            MenuItem::new(t!("look_again")).on_select(|_, cx| {
                cx.global::<Shell>().hub.clone().update(cx, |hub, cx| hub.look_again(cx));
            }),
            MenuItem::new(t!("by_address")).on_select(|_, cx| open_page(Page::Settings, cx)),
            MenuItem::new(t!("show_received")).on_select(move |_, cx| {
                if let Some(folder) = &folder {
                    cx.open_with_system(folder);
                }
            }),
            MenuItem::separator(),
            MenuItem::new(t!("quit")).on_select(|_, cx| cx.quit()),
        ])
}

pub fn starts_at_login(cx: &App) -> bool {
    cx.global::<Shell>().starts_at_login
}

pub fn start_at_login(on: bool, window: &mut Window, cx: &mut App) {
    let set = lifecycle::set_start_at_login(NAME, on, cx);
    let window = window.window_handle();
    cx.spawn(async move |cx| match set.await {
        Ok(()) => cx.update(|cx| {
            cx.global_mut::<Shell>().starts_at_login = on;
            let _ = window.update(cx, |_, window, _| window.refresh());
        }),
        Err(error) => log::error!("cannot change whether Para Send starts at login: {error}"),
    })
    .detach();
}
