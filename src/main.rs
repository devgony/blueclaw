// No console window next to the tray icon on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use auto_launch::{AutoLaunch, AutoLaunchBuilder, MacOSLaunchMode};
use blueclaw::ble;
use blueclaw::config::{self, Config};
use blueclaw::history::History;
use blueclaw::icon;
use blueclaw::model::{self, Command, Model, View};
use tray_icon::menu::{CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::WindowId;

/// ZMK's page on the options that make the central half report the other one.
const SETUP_GUIDE: &str = "https://zmk.dev/docs/config/battery#peripheral-battery-monitoring";
/// Texts such as "charged 2 days ago" go stale without any event; redo them
/// this often.
const REFRESH: Duration = Duration::from_secs(60 * 60);

const QUIT: &str = "quit";
const GUIDE: &str = "guide";
const SWAP_SIDES: &str = "swap-sides";
const CORRECTION: &str = "correction";
const SHOW_LAYER: &str = "show-layer";
const MOST_RECENT: &str = "most-recent";
const START_AT_LOGIN: &str = "start-at-login";
/// Prefix of the menu id of a keyboard to pin; the keyboard's id follows.
const KEYBOARD: &str = "keyboard:";

enum UserEvent {
    Ble(ble::Event),
    Menu(MenuEvent),
}

fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// Pixel sizes of the crab and of the image it is centred in.
fn icon_sizes() -> (u32, u32) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
        // SAFETY: GetSystemMetrics has no preconditions.
        let small_icon = unsafe { GetSystemMetrics(SM_CXSMICON) };
        let size = u32::try_from(small_icon).unwrap_or(0).max(16);
        (size, size)
    }
    #[cfg(not(windows))]
    {
        // The menu bar scales the image to its full 22 pt height (44 px on a
        // Retina display); the crab keeps the 18 pt of a regular menu bar icon.
        (36, 44)
    }
}

fn tray_image(icon: &icon::Icon) -> Icon {
    let (crab, canvas) = icon_sizes();
    let pixels = icon::centered(&icon::render(icon, crab), crab, canvas);
    Icon::from_rgba(pixels, canvas, canvas).expect("the pixel buffer matches the image size")
}

fn add(menu: &Menu, item: &dyn IsMenuItem) {
    menu.append(item).expect("a new item can be added to a new menu");
}

/// Registers this executable to start when the user logs in. `None` when the
/// OS will not say where the executable is.
fn login_item() -> Option<AutoLaunch> {
    let executable = std::env::current_exe().ok()?;
    AutoLaunchBuilder::new()
        .set_app_name("blueclaw")
        .set_app_path(executable.to_str()?)
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .build()
        .ok()
}

/// `start_at_login` is `None` when the login item cannot be managed.
fn build_menu(model: &model::Menu, start_at_login: Option<bool>) -> Menu {
    let menu = Menu::new();
    for line in &model.lines {
        add(&menu, &MenuItem::new(line, false, None));
    }
    add(&menu, &PredefinedMenuItem::separator());

    if !model.keyboards.is_empty() {
        let keyboards = Submenu::new("Keyboard", true);
        let unpinned = model.keyboards.iter().all(|choice| !choice.pinned);
        keyboards
            .append(&CheckMenuItem::with_id(MOST_RECENT, "Most recently active", true, unpinned, None))
            .expect("a new item can be added to a new menu");
        for choice in &model.keyboards {
            let id = format!("{KEYBOARD}{}", choice.id);
            keyboards
                .append(&CheckMenuItem::with_id(id, &choice.name, true, choice.pinned, None))
                .expect("a new item can be added to a new menu");
        }
        add(&menu, &keyboards);
    }
    if let Some((swap_sides, correction)) = model.settings {
        add(&menu, &CheckMenuItem::with_id(SWAP_SIDES, "Swap left and right", true, swap_sides, None));
        add(&menu, &CheckMenuItem::with_id(CORRECTION, "Correct for the LiPo curve", true, correction, None));
    }
    add(&menu, &CheckMenuItem::with_id(SHOW_LAYER, "Show the layer on the crab", true, model.show_layer, None));
    if model.setup_hint {
        add(&menu, &MenuItem::with_id(GUIDE, "Other half missing? Firmware setup…", true, None));
    }
    if let Some(enabled) = start_at_login {
        add(&menu, &CheckMenuItem::with_id(START_AT_LOGIN, "Start at login", true, enabled, None));
    }
    add(&menu, &PredefinedMenuItem::separator());
    add(&menu, &MenuItem::with_id(QUIT, "Quit blueclaw", true, None));
    menu
}

fn open_in_browser(url: &str) {
    let opener = if cfg!(windows) { "explorer" } else { "open" };
    if let Err(error) = std::process::Command::new(opener).arg(url).spawn() {
        eprintln!("blueclaw: cannot open {url}: {error}");
    }
}

struct App {
    model: Model,
    tray: Option<TrayIcon>,
    /// What the tray currently shows.
    shown: Option<View>,
    login: Option<AutoLaunch>,
}

impl App {
    /// Brings the tray up to date. The menu is rebuilt when its content
    /// changed, and after every click: a clicked check item has already
    /// flipped its own mark.
    fn refresh(&mut self, rebuild_menu: bool) {
        let Some(tray) = &self.tray else {
            return;
        };
        let view = self.model.view(unix_now());
        let shown = self.shown.as_ref();

        if shown.map(|shown| shown.icon) != Some(view.icon)
            && let Err(error) = tray.set_icon(Some(tray_image(&view.icon)))
        {
            eprintln!("blueclaw: cannot update the icon: {error}");
        }
        if shown.map(|shown| &shown.tooltip) != Some(&view.tooltip)
            && let Err(error) = tray.set_tooltip(Some(&view.tooltip))
        {
            eprintln!("blueclaw: cannot update the tooltip: {error}");
        }
        if rebuild_menu || shown.map(|shown| &shown.menu) != Some(&view.menu) {
            let start_at_login = self.login.as_ref().and_then(|login| login.is_enabled().ok());
            tray.set_menu(Some(Box::new(build_menu(&view.menu, start_at_login))));
        }
        self.shown = Some(view);
    }

    fn toggle_start_at_login(&self) {
        let Some(login) = &self.login else {
            return;
        };
        let toggled = match login.is_enabled() {
            Ok(true) => login.disable(),
            Ok(false) => login.enable(),
            Err(error) => Err(error),
        };
        if let Err(error) = toggled {
            eprintln!("blueclaw: cannot change the login item: {error}");
        }
    }

    fn clicked(&mut self, event_loop: &ActiveEventLoop, id: &str) {
        let command = match id {
            QUIT => return event_loop.exit(),
            GUIDE => return open_in_browser(SETUP_GUIDE),
            START_AT_LOGIN => return self.toggle_start_at_login(),
            SWAP_SIDES => Command::ToggleSwapSides,
            CORRECTION => Command::ToggleCorrection,
            SHOW_LAYER => Command::ToggleShowLayer,
            MOST_RECENT => Command::Pin(None),
            _ => match id.strip_prefix(KEYBOARD) {
                Some(keyboard) => Command::Pin(Some(keyboard.to_owned())),
                None => return,
            },
        };
        if let Err(error) = self.model.run(command) {
            eprintln!("blueclaw: cannot save the settings: {error}");
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        match cause {
            // The tray icon can only be created once the event loop runs.
            StartCause::Init => match TrayIconBuilder::new().with_icon(tray_image(&icon::Icon::OFFLINE)).build() {
                Ok(tray) => self.tray = Some(tray),
                Err(error) => {
                    eprintln!("blueclaw: cannot create the tray icon: {error}");
                    return event_loop.exit();
                }
            },
            StartCause::ResumeTimeReached { .. } => {}
            _ => return,
        }
        self.refresh(false);
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + REFRESH));
    }

    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Ble(event) => {
                self.model.apply(event, unix_now());
                self.refresh(false);
            }
            UserEvent::Menu(event) => {
                self.clicked(event_loop, &event.id.0);
                self.refresh(true);
            }
        }
    }

    fn window_event(&mut self, _event_loop: &ActiveEventLoop, _window: WindowId, _event: WindowEvent) {}
}

fn tray() -> Result<(), Box<dyn std::error::Error>> {
    let (config_path, history_path) = config::paths().ok_or("the OS reports no per-user data directory")?;
    let config = Config::load(&config_path).unwrap_or_else(|error| {
        eprintln!("blueclaw: ignoring {}: {error}", config_path.display());
        Config::default()
    });
    let history = History::load(history_path)?;

    let mut builder = EventLoop::<UserEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        // A menu bar item only: no Dock icon, no app menu.
        builder.with_activation_policy(ActivationPolicy::Accessory);
    }
    let event_loop = builder.build()?;

    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = proxy.send_event(UserEvent::Menu(event));
    })));
    let proxy = event_loop.create_proxy();
    std::thread::spawn(move || {
        ble::run(move |event| {
            let _ = proxy.send_event(UserEvent::Ble(event));
        })
    });

    let model = Model::new(config, config_path, history);
    let mut app = App { model, tray: None, shown: None, login: login_item() };
    event_loop.run_app(&mut app)?;
    Ok(())
}

fn probe(seconds: u64) -> ble::Result<()> {
    // Built without a console on Windows: borrow the one of the terminal this
    // was started from, so the output shows up there.
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // SAFETY: AttachConsole has no preconditions; failing leaves the process without a console.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?
        .block_on(ble::probe(Duration::from_secs(seconds)))
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        None => tray().map_err(|error| error.to_string()),
        Some("probe") => {
            let seconds = args.next().and_then(|seconds| seconds.parse().ok()).unwrap_or(10);
            probe(seconds).map_err(|error| error.to_string())
        }
        Some(_) => Err("usage: blueclaw [probe [seconds]]".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("blueclaw: {error}");
            ExitCode::FAILURE
        }
    }
}
