//! What is there when nothing is on screen: the tray icon, the shortcut, the one running copy, and the popover they
//! open.

use parallax::{
    OpenedBy,
    gpui::{
        self, ActivationPolicy, AnyWindowHandle, AppContext as _, Bounds, Global, Menu, Point, QuitMode,
        TitlebarOptions, WindowBounds, WindowKind, point,
    },
    icons::icon,
    prelude::*,
    widgets::{ControlSize, DropdownMenu, MenuItem},
};
use parallax_desktop_app_lifecycle::{self as lifecycle, SingleInstance, claim_single_instance};
use parallax_global_keyboard_shortcuts::{GlobalShortcut, register_global_shortcut};
use parallax_notifications::{self as notifications, Notification};
use parallax_tray_icon::{
    IconBounds, Tray, TrayConfig, TrayEvent, TrayImage, TrayMenuItem, popup_bounds_beside, show_tray_icon,
};

use crate::{
    devices,
    hub::{Hub, News, Place},
    popover::{self, Popover},
    theme,
    window::{self, MainWindow},
};

const APP_ID: &str = "io.github.xuckless.parasend";
const NAME: &str = "Para Send";
const SHORTCUT: &str = "Ctrl+Alt+S";
pub const SHORTCUT_SHOWN: &str = if cfg!(target_os = "macos") { "⌃⌥S" } else { "Ctrl+Alt+S" };

actions!(para_send, [Quit, CloseWindow]);
/// 44 x 44 RGBA, drawn by `assets/make_tray.py`.
const ICON: &[u8] = include_bytes!("../assets/tray.rgba");

struct Shell {
    hub: Entity<Hub>,
    popover: Showing,
    main: Showing,
    /// Where the tray icon was when last clicked. Linux never says.
    icon: Option<IconBounds>,
    /// Pixels per point on the icon's screen, learnt from the popover itself: only a window knows it.
    scale: f32,
    starts_at_login: bool,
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
    cx.set_activation_policy(ActivationPolicy::Accessory);
    cx.set_quit_mode(QuitMode::Explicit);
    parallax::widgets::init(cx);
    popover::bind_keys(cx);
    devices::bind_keys(cx);
    if let Err(error) = notifications::listen(cx) {
        log::warn!("notifications can't be answered: {error}");
    }
    parallax::on_app_opened(cx, |opened, cx| match opened.by {
        OpenedBy::Notification => open_popover(cx),
        _ => open_window(cx),
    });
    cx.on_action(|_: &Quit, cx| cx.quit());
    let (close, quit) = if cfg!(target_os = "macos") { ("cmd-w", "cmd-q") } else { ("ctrl-w", "ctrl-q") };
    cx.bind_keys([KeyBinding::new(close, CloseWindow, None), KeyBinding::new(quit, Quit, None)]);
    cx.set_menus([
        Menu::new(NAME).items([gpui::MenuItem::action("Quit Para Send", Quit)]),
        Menu::new("File").items([gpui::MenuItem::action("Close", CloseWindow)]),
    ]);
    cx.on_window_closed(|cx, closed| {
        let shell = cx.global_mut::<Shell>();
        if matches!(shell.main, Showing::Window(window) if window.window_id() == closed) {
            shell.main = Showing::Nothing;
            let hub = shell.hub.clone();
            hub.update(cx, |hub, cx| hub.forget_finished(cx));
            cx.set_activation_policy(ActivationPolicy::Accessory);
        }
    })
    .detach();

    let hub = cx.new(|cx| {
        let mut hub = Hub::new(Place::of_this_computer(), cx);
        hub.appear();
        hub
    });
    let is_new = hub.read(cx).is_new;
    cx.subscribe(&hub, |_, news, cx| announce(news, cx)).detach();
    cx.set_global(Shell {
        hub,
        popover: Showing::Nothing,
        main: Showing::Nothing,
        icon: None,
        scale: if cfg!(target_os = "macos") { 2. } else { 1. },
        starts_at_login: false,
        _tray: None,
        _shortcut: None,
        _only_copy: only_copy,
    });

    let tray = show_tray_icon(tray_config(), on_tray, cx);
    let shortcut = register_global_shortcut(SHORTCUT, "Open Para Send", toggle, cx);
    let at_login = lifecycle::is_start_at_login(NAME, cx);
    cx.spawn(async move |cx| {
        let (tray, shortcut, at_login) = (tray.await, shortcut.await, at_login.await);
        cx.update(|cx| {
            let has_tray = tray.is_ok();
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

fn tray_config() -> TrayConfig {
    // A Mac would show a menu instead of telling us about the click. GNOME shows nothing but the menu.
    let menu = if cfg!(target_os = "macos") {
        Vec::new()
    } else {
        vec![
            TrayMenuItem::item("popover", "Send or Receive"),
            TrayMenuItem::item("window", "Open Para Send"),
            TrayMenuItem::Separator,
            TrayMenuItem::item("quit", "Quit"),
        ]
    };
    TrayConfig {
        image: TrayImage { rgba: ICON.to_vec(), width: 44, height: 44, is_template: true },
        tooltip: Some(NAME.to_owned()),
        menu,
    }
}

fn on_tray(event: TrayEvent, cx: &mut App) {
    match event {
        TrayEvent::Clicked { icon, .. } => {
            cx.global_mut::<Shell>().icon = icon;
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
    let (hub, scale, bounds) = (shell.hub.clone(), shell.scale, place(shell, cx));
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
            let real = window.update(cx, |_, window, _| window.scale_factor()).unwrap_or(scale);
            // Put in the wrong place by a wrong guess, which happens once at most.
            if real != scale && cx.global::<Shell>().icon.is_some() {
                cx.global_mut::<Shell>().scale = real;
                let _ = window.update(cx, |_, window, _| window.remove_window());
                cx.global_mut::<Shell>().popover = Showing::Nothing;
                return open_popover(cx);
            }
            ask_to_notify(window, cx);
        });
    })
    .detach();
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
    cx.set_activation_policy(ActivationPolicy::Regular);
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
                Ok(window) => Showing::Window(window.into()),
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
    let beside = shell.icon.and_then(|icon| popup_bounds_beside(icon, shell.scale, popover, cx));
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
    let (id, title, body) = match news {
        // On the clipboard is nowhere to be seen, so this is always said.
        News::Copied { from } => ("copied", format!("{from} put something on your clipboard"), String::new()),
        _ if is_open => return,
        News::Asked(from) => ("asked", format!("{from} is waiting for your answer"), "Click to answer".to_owned()),
        News::Received { from, title } => ("received", format!("From {from}"), title.clone()),
        News::Failed { from, why } => ("failed", format!("Something from {from} didn't arrive"), why.clone()),
    };
    let shown = notifications::show(Notification::new(id, title).body(body), cx);
    cx.spawn(async move |_| {
        if let Err(error) = shown.await {
            log::warn!("cannot notify: {error}");
        }
    })
    .detach();
}

/// The popover's menu.
pub fn menu(cx: &App) -> impl IntoElement + use<> {
    let folder = cx.global::<Shell>().hub.read(cx).folder();
    DropdownMenu::new("more")
        .accessibility_label("More")
        .trigger(
            Button::new("more-button")
                .variant(ButtonVariant::Ghost)
                .size(ControlSize::Medium)
                .accessibility_label("More")
                .icon(icon("ellipsis")),
        )
        .items([
            MenuItem::new("Open Para Send").on_select(|_, cx| {
                close_popover(cx);
                open_window(cx);
            }),
            MenuItem::new("Show Received Files").on_select(move |_, cx| {
                if let Some(folder) = &folder {
                    cx.open_with_system(folder);
                }
            }),
            MenuItem::separator(),
            MenuItem::new("Quit Para Send").on_select(|_, cx| cx.quit()),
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
