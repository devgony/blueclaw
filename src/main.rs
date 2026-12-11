// No console window next to the tray icon on Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use auto_launch::{AutoLaunch, AutoLaunchBuilder, MacOSLaunchMode, WindowsEnableMode};
use blueclaw::battery::Source;
use blueclaw::ble;
use blueclaw::config::{self, Config, Thresholds};
use blueclaw::history::History;
use blueclaw::icon;
use blueclaw::model::{self, Command, Model};
use tray_icon::menu::{
    CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};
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
const SHOW_LAYER: &str = "show-layer";
const MOST_RECENT: &str = "most-recent";
const START_AT_LOGIN: &str = "start-at-login";
const WARNING_THRESHOLD: &str = "warning-threshold:";
const CRITICAL_THRESHOLD: &str = "critical-threshold:";
// Menu ids about one keyboard end in that keyboard's id, which may itself
// contain colons.
/// `keyboard:<id>`: pin the keyboard.
const KEYBOARD: &str = "keyboard:";
/// `correction:<id>`: toggle the keyboard's LiPo correction.
const CORRECTION: &str = "correction:";
/// `sides:<left>:<right>:<id>`: put these batteries on the claws.
const SIDES: &str = "sides:";

enum UserEvent {
    Ble(ble::Event),
    Menu(MenuEvent),
    /// The taskbar was created anew or moved, or the scale of a display changed.
    #[cfg(windows)]
    TaskbarChanged,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Pixels per point of the icon. Only macOS sizes it in points; two pixels to
/// the point keep it sharp on a Retina display.
const ICON_SCALE: f64 = 2.0;

/// Pixel size (width, height) of the tray icon.
fn icon_size() -> (u32, u32) {
    #[cfg(windows)]
    {
        // The tray gives a square and nothing more: the claws take all of it.
        let size = taskbar::small_icon();
        (size, size)
    }
    #[cfg(not(windows))]
    {
        // 29 x 18 pt: the height of a regular menu bar icon, and the width
        // that keeps two claws of that height claw-shaped. The menu bar lets
        // an item be as wide as its image.
        (58, 36)
    }
}

fn tray_image(icon: &icon::Icon, (width, height): (u32, u32)) -> Icon {
    Icon::from_rgba_with_scale(icon::render(icon, width, height), width, height, ICON_SCALE)
        .expect("the pixel buffer matches the image size")
}

/// The notification area: how large it draws an icon, and word of when that
/// may have changed. Nothing else gives that word: neither the tray icon nor
/// the event loop passes on what the shell and the system announce.
#[cfg(windows)]
mod taskbar {
    use std::cell::Cell;
    use std::ptr;
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITORINFO,
        MonitorFromWindow,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, FindWindowW, MSGFLT_ALLOW,
        RegisterClassW, RegisterWindowMessageW, SM_CXSMICON, SPI_SETWORKAREA, SWP_NOACTIVATE,
        SWP_NOZORDER, SetWindowPos, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_SETTINGCHANGE, WNDCLASSW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows_sys::w;
    use winit::event_loop::EventLoopProxy;

    use super::UserEvent;

    /// The number of the shell's "TaskbarCreated" message, and whom to tell.
    static WATCH: OnceLock<(u32, EventLoopProxy<UserEvent>)> = OnceLock::new();
    thread_local! {
        static WATCHER: Cell<HWND> = const { Cell::new(ptr::null_mut()) };
    }

    /// Our per-monitor-aware window follows the notification area so it hears
    /// scale changes even on a secondary display. Fall back to Explorer's own
    /// window when the watcher is unavailable.
    fn dpi_window() -> HWND {
        // SAFETY: the class name is NUL-terminated. The watcher lives on this
        // thread; none of these calls transfers ownership of either window.
        unsafe {
            let shell = FindWindowW(w!("Shell_TrayWnd"), ptr::null());
            let watcher = WATCHER.get();
            if shell.is_null() || watcher.is_null() {
                return shell;
            }
            let monitor = MonitorFromWindow(shell, MONITOR_DEFAULTTONEAREST);
            if MonitorFromWindow(watcher, MONITOR_DEFAULTTONULL) != monitor {
                let mut info = MONITORINFO {
                    cbSize: size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                if GetMonitorInfoW(monitor, &mut info) == 0 {
                    return shell;
                }
                // Use the monitor centre, not the edge of an auto-hidden
                // taskbar. The move can synchronously queue another refresh.
                let area = info.rcMonitor;
                let (x, y) = (
                    area.left.midpoint(area.right),
                    area.top.midpoint(area.bottom),
                );
                if SetWindowPos(
                    watcher,
                    ptr::null_mut(),
                    x,
                    y,
                    1,
                    1,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                ) == 0
                {
                    return shell;
                }
            }
            watcher
        }
    }

    /// Physical tray pixels (16, 20, 24 or 32 at 100, 125, 150 or 200% scale).
    pub fn small_icon() -> u32 {
        let window = dpi_window();
        // SAFETY: GetDpiForWindow returns zero for a missing window; the
        // system DPI is the fallback while Explorer is starting.
        let size = unsafe {
            let dpi = GetDpiForWindow(window);
            let dpi = if dpi == 0 { GetDpiForSystem() } else { dpi };
            GetSystemMetricsForDpi(SM_CXSMICON, dpi)
        };
        u32::try_from(size).unwrap_or(0).max(16)
    }

    unsafe extern "system" fn window_proc(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // The taskbar broadcasts "TaskbarCreated" when it starts, and also
        // when the scale of the primary display changes. WM_DPICHANGED is
        // about the display the watcher is on, which is the taskbar's. The
        // other two tell of a taskbar that may now be on another display, or
        // has another height: its height follows the scale.
        let relevant = match message {
            WM_DPICHANGED | WM_DISPLAYCHANGE => true,
            WM_SETTINGCHANGE => wparam == SPI_SETWORKAREA as WPARAM,
            _ => WATCH
                .get()
                .is_some_and(|(taskbar_created, _)| message == *taskbar_created),
        };
        if relevant && let Some((_, proxy)) = WATCH.get() {
            // Only queued: the refresh then runs outside this call, and after
            // the tray icon, which handles "TaskbarCreated" by adding again
            // the icon it has. Once the event loop is gone, nobody listens.
            let _ = proxy.send_event(UserEvent::TaskbarChanged);
        }
        // SAFETY: these are the arguments of the message being handled.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    /// Creates a hidden top-level window: the shell and the system announce
    /// such changes to those only. To be called on the thread of the event
    /// loop, which is the one that then receives the messages.
    pub fn watch(proxy: EventLoopProxy<UserEvent>) {
        // SAFETY: the strings are NUL-terminated constants, the class is
        // registered before it is used, and `window_proc` stays valid for as
        // long as the process runs.
        unsafe {
            let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
            if taskbar_created == 0 {
                eprintln!(
                    "blueclaw: cannot register taskbar notifications: {}",
                    std::io::Error::last_os_error()
                );
                return;
            }
            if WATCH.set((taskbar_created, proxy)).is_err() {
                return;
            }
            let instance = GetModuleHandleW(ptr::null());
            let class_name = w!("blueclaw_taskbar_watch");
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: instance,
                lpszClassName: class_name,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                eprintln!(
                    "blueclaw: cannot register the taskbar watcher: {}",
                    std::io::Error::last_os_error()
                );
                return;
            }
            // Never shown, and one pixel: a popup has no least size, so it is
            // on one display only. A tool window stays out of the taskbar for
            // good. It starts on the primary display, whose corner this is;
            // the first look at the size of the icon moves it if need be.
            let window = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class_name,
                ptr::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                ptr::null_mut(),
                ptr::null_mut(),
                instance,
                ptr::null(),
            );
            if window.is_null() {
                eprintln!(
                    "blueclaw: cannot watch the taskbar: {}",
                    std::io::Error::last_os_error()
                );
                return;
            }
            // The taskbar runs unelevated. Let this one message of it through
            // to this window even when this process is elevated; without
            // that, such a process just does not hear of a new taskbar.
            if ChangeWindowMessageFilterEx(window, taskbar_created, MSGFLT_ALLOW, ptr::null_mut())
                == 0
            {
                let error = std::io::Error::last_os_error();
                eprintln!("blueclaw: cannot let the taskbar's message through: {error}");
            }
            WATCHER.set(window);
        }
    }
}

/// Registers this executable to start when the user logs in, for this user
/// only. `None` when the OS will not say where the executable is, or when
/// that is in the Nix store: such a path belongs to one version, and the
/// login item would go on starting it after an upgrade.
fn login_item() -> Option<AutoLaunch> {
    let executable = std::env::current_exe().ok()?;
    if executable.starts_with("/nix/store") {
        return None;
    }
    let login = AutoLaunchBuilder::new()
        .set_app_name("blueclaw")
        .set_app_path(executable.to_str()?)
        .set_macos_launch_mode(MacOSLaunchMode::LaunchAgent)
        .set_windows_enable_mode(WindowsEnableMode::CurrentUser)
        .build()
        .ok()?;
    // The registration names a path. Renew it, so that an app that was moved
    // still starts from where it is now.
    if login.is_enabled().unwrap_or(false)
        && let Err(error) = login.enable()
    {
        eprintln!("blueclaw: cannot renew the login item: {error}");
    }
    Some(login)
}

fn add(menu: &Menu, item: &dyn IsMenuItem) {
    menu.append(item)
        .expect("a new item can be added to a new menu");
}

fn add_to(submenu: &Submenu, item: &dyn IsMenuItem) {
    submenu
        .append(item)
        .expect("a new item can be added to a new menu");
}

fn half_name(source: Source) -> String {
    match source {
        Source::Central => "central half".into(),
        Source::Peripheral(index) => format!("relayed half {index}"),
    }
}

#[derive(Clone, Copy)]
enum BatteryThreshold {
    Warning,
    Critical,
}

impl BatteryThreshold {
    fn value(self, thresholds: Thresholds) -> u8 {
        match self {
            Self::Warning => thresholds.warning(),
            Self::Critical => thresholds.critical(),
        }
    }

    fn with_value(self, thresholds: Thresholds, value: u8) -> Option<Thresholds> {
        match self {
            Self::Warning => Thresholds::new(value, thresholds.critical()),
            Self::Critical => Thresholds::new(thresholds.warning(), value),
        }
    }

    fn choose(self, thresholds: Thresholds, choice: &str) -> Option<Thresholds> {
        let value = match choice {
            "decrease" => self.value(thresholds).checked_sub(1)?,
            "increase" => self.value(thresholds).checked_add(1)?,
            percent => percent.parse().ok()?,
        };
        self.with_value(thresholds, value)
    }
}

fn threshold_menu(color: BatteryThreshold, thresholds: Thresholds) -> Submenu {
    let (label, prefix, presets): (&str, &str, &[u8]) = match color {
        BatteryThreshold::Warning => (
            "Yellow threshold",
            WARNING_THRESHOLD,
            &[10, 15, 20, 25, 30, 40],
        ),
        BatteryThreshold::Critical => ("Red threshold", CRITICAL_THRESHOLD, &[0, 5, 10, 15, 20]),
    };
    let current = color.value(thresholds);
    let menu = Submenu::new(format!("{label}: {current}%"), true);
    for &value in presets {
        let id = format!("{prefix}{value}");
        let label = format!("{value}%");
        let enabled = color.with_value(thresholds, value).is_some();
        add_to(
            &menu,
            &CheckMenuItem::with_id(id, label, enabled, value == current, None),
        );
    }
    add_to(&menu, &PredefinedMenuItem::separator());
    for (action, label) in [
        ("decrease", "Decrease by 1%"),
        ("increase", "Increase by 1%"),
    ] {
        let enabled = color.choose(thresholds, action).is_some();
        add_to(
            &menu,
            &MenuItem::with_id(format!("{prefix}{action}"), label, enabled, None),
        );
    }
    menu
}

/// The menu, and its status rows from the top down. `start_at_login` is
/// `None` when the login item cannot be managed.
fn build_menu(model: &model::Menu, start_at_login: Option<bool>) -> (Menu, Vec<MenuItem>) {
    let menu = Menu::new();
    let status: Vec<MenuItem> = model
        .lines
        .iter()
        .map(|line| MenuItem::new(line, false, None))
        .collect();
    for row in &status {
        add(&menu, row);
    }
    add(&menu, &PredefinedMenuItem::separator());

    if !model.keyboards.is_empty() {
        let keyboards = Submenu::new("Keyboard", true);
        let unpinned = model.keyboards.iter().all(|choice| !choice.pinned);
        add_to(
            &keyboards,
            &CheckMenuItem::with_id(MOST_RECENT, "Most recently active", true, unpinned, None),
        );
        for choice in &model.keyboards {
            let id = format!("{KEYBOARD}{}", choice.id);
            add_to(
                &keyboards,
                &CheckMenuItem::with_id(id, &choice.name, true, choice.pinned, None),
            );
        }
        add(&menu, &keyboards);
    }
    if let Some(keyboard) = &model.keyboard {
        if !keyboard.layouts.is_empty() {
            let claws = Submenu::new("Claws", true);
            for &(left, right) in &keyboard.layouts {
                let id = format!("{SIDES}{left}:{right}:{}", keyboard.id);
                let label = format!("Left: {}, right: {}", half_name(left), half_name(right));
                add_to(
                    &claws,
                    &CheckMenuItem::with_id(id, label, true, keyboard.sides == (left, right), None),
                );
            }
            add(&menu, &claws);
        }
        let id = format!("{CORRECTION}{}", keyboard.id);
        add(
            &menu,
            &CheckMenuItem::with_id(
                id,
                "Correct for the LiPo curve",
                true,
                keyboard.correction,
                None,
            ),
        );
    }
    let colors = Submenu::new("Battery colors", true);
    add_to(
        &colors,
        &threshold_menu(BatteryThreshold::Warning, model.thresholds),
    );
    add_to(
        &colors,
        &threshold_menu(BatteryThreshold::Critical, model.thresholds),
    );
    add(&menu, &colors);
    add(
        &menu,
        &CheckMenuItem::with_id(
            SHOW_LAYER,
            "Show the layer on the icon",
            true,
            model.show_layer,
            None,
        ),
    );
    if model.setup_hint {
        add(
            &menu,
            &MenuItem::with_id(GUIDE, "Other half missing? Firmware setup…", true, None),
        );
    }
    if let Some(enabled) = start_at_login {
        add(
            &menu,
            &CheckMenuItem::with_id(START_AT_LOGIN, "Start at login", true, enabled, None),
        );
    }
    add(&menu, &PredefinedMenuItem::separator());
    add(&menu, &MenuItem::with_id(QUIT, "Quit blueclaw", true, None));
    (menu, status)
}

/// The command behind a menu id that names a keyboard.
fn keyboard_command(id: &str) -> Option<Command> {
    if let Some(keyboard) = id.strip_prefix(KEYBOARD) {
        return Some(Command::Pin(Some(keyboard.to_owned())));
    }
    if let Some(keyboard) = id.strip_prefix(CORRECTION) {
        return Some(Command::ToggleCorrection {
            id: keyboard.to_owned(),
        });
    }
    let mut fields = id.strip_prefix(SIDES)?.splitn(3, ':');
    let left = fields.next()?.parse().ok()?;
    let right = fields.next()?.parse().ok()?;
    Some(Command::SetSides {
        id: fields.next()?.to_owned(),
        left,
        right,
    })
}

fn threshold_command(id: &str, thresholds: Thresholds) -> Option<Command> {
    let (color, choice) = if let Some(choice) = id.strip_prefix(WARNING_THRESHOLD) {
        (BatteryThreshold::Warning, choice)
    } else {
        (
            BatteryThreshold::Critical,
            id.strip_prefix(CRITICAL_THRESHOLD)?,
        )
    };
    color.choose(thresholds, choice).map(Command::SetThresholds)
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
    // What the tray currently shows. Each is set only once the tray took it,
    // so a refused update is tried again at the next refresh.
    /// The icon, and the pixel size it was drawn at.
    icon: Option<(icon::Icon, (u32, u32))>,
    tooltip: Option<String>,
    menu: Option<model::Menu>,
    /// The status rows of that menu. What they say changes with every layer
    /// key; the rest of the menu rarely does.
    status: Vec<MenuItem>,
    login: Option<AutoLaunch>,
    /// The "Start at login" mark in the menu; `None` when there is no such item.
    start_at_login: Option<bool>,
}

impl App {
    /// Brings the tray up to date. The menu is rebuilt when its rows changed,
    /// and after every click: a clicked check item has already flipped its
    /// own mark. Status lines that only say something else are changed in
    /// place, which an open menu follows.
    fn refresh(&mut self, rebuild_menu: bool) {
        let Some(tray) = &self.tray else {
            return;
        };
        let view = self.model.view(unix_now());

        // The size is part of what is shown: the scale of the taskbar's
        // display can change while the battery does not.
        let icon = (view.icon, icon_size());
        if self.icon != Some(icon) {
            match tray.set_icon(Some(tray_image(&icon.0, icon.1))) {
                Ok(()) => self.icon = Some(icon),
                Err(error) => eprintln!("blueclaw: cannot update the icon: {error}"),
            }
        }
        if self.tooltip.as_ref() != Some(&view.tooltip) {
            match tray.set_tooltip(Some(&view.tooltip)) {
                Ok(()) => self.tooltip = Some(view.tooltip),
                Err(error) => eprintln!("blueclaw: cannot update the tooltip: {error}"),
            }
        }
        // The login item can be changed outside the app, in the OS settings.
        let start_at_login = self
            .login
            .as_ref()
            .and_then(|login| login.is_enabled().ok());
        if let Some(shown) = &mut self.menu
            && !rebuild_menu
            && self.start_at_login == start_at_login
            && view.menu.same_rows(shown)
        {
            let rows = self.status.iter().zip(&mut shown.lines);
            for ((row, said), line) in rows.zip(view.menu.lines) {
                if *said != line {
                    row.set_text(&line);
                    *said = line;
                }
            }
        } else {
            let (menu, status) = build_menu(&view.menu, start_at_login);
            tray.set_menu(Some(Box::new(menu)));
            self.menu = Some(view.menu);
            self.status = status;
            self.start_at_login = start_at_login;
        }
    }

    /// Does what the clicked item showed: turns starting at login on if it
    /// was unmarked, off if it was marked.
    fn toggle_start_at_login(&self) {
        let (Some(login), Some(marked)) = (&self.login, self.start_at_login) else {
            return;
        };
        let toggled = if marked {
            login.disable()
        } else {
            login.enable()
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
            SHOW_LAYER => Command::ToggleShowLayer,
            MOST_RECENT => Command::Pin(None),
            _ => match keyboard_command(id)
                .or_else(|| threshold_command(id, self.menu.as_ref()?.thresholds))
            {
                Some(command) => command,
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
            StartCause::Init => {
                let icon = (icon::Icon::Offline, icon_size());
                match TrayIconBuilder::new()
                    .with_icon(tray_image(&icon.0, icon.1))
                    .build()
                {
                    Ok(tray) => {
                        self.tray = Some(tray);
                        // The refresh below need not draw it again.
                        self.icon = Some(icon);
                    }
                    Err(error) => {
                        eprintln!("blueclaw: cannot create the tray icon: {error}");
                        return event_loop.exit();
                    }
                }
            }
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
            #[cfg(windows)]
            UserEvent::TaskbarChanged => self.refresh(false),
        }
    }

    fn window_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _window: WindowId,
        _event: WindowEvent,
    ) {
    }
}

fn tray() -> Result<(), Box<dyn std::error::Error>> {
    let (config_path, history_path) =
        config::paths().ok_or("the OS reports no per-user data directory")?;
    let (config, writable) = Config::load_for_editing(&config_path, unix_now());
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
    // Clicks and pointer moves over the icon are not used. Without a handler
    // they pile up in a queue nobody reads.
    TrayIconEvent::set_event_handler(Some(|_| {}));
    // After the event loop is built: that is what makes the process aware of
    // the scale of each display.
    #[cfg(windows)]
    taskbar::watch(event_loop.create_proxy());
    let proxy = event_loop.create_proxy();
    std::thread::spawn(move || {
        ble::run(move |event| {
            let _ = proxy.send_event(UserEvent::Ble(event));
        })
    });

    let model = Model::new(config, writable.then_some(config_path), history);
    let mut app = App {
        model,
        tray: None,
        icon: None,
        tooltip: None,
        menu: None,
        status: Vec::new(),
        login: login_item(),
        start_at_login: None,
    };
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
            let seconds = args
                .next()
                .and_then(|seconds| seconds.parse().ok())
                .unwrap_or(10);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_carry_the_keyboard_even_when_its_id_has_colons() {
        // A Windows device id.
        let keyboard = "BluetoothLE#BluetoothLE00:1a:7d:da:71:13-dd:d6:8c:fd:f9:fa";
        assert_eq!(
            keyboard_command(&format!("{SIDES}peripheral0:central:{keyboard}")),
            Some(Command::SetSides {
                id: keyboard.into(),
                left: Source::Peripheral(0),
                right: Source::Central
            })
        );
        assert_eq!(
            keyboard_command(&format!("{CORRECTION}{keyboard}")),
            Some(Command::ToggleCorrection {
                id: keyboard.into()
            })
        );
        assert_eq!(
            keyboard_command(&format!("{KEYBOARD}{keyboard}")),
            Some(Command::Pin(Some(keyboard.into())))
        );
        assert_eq!(keyboard_command("sides:left:right:kbd"), None);
        assert_eq!(keyboard_command("sides:central"), None);
        assert_eq!(keyboard_command(QUIT), None);
    }

    #[test]
    fn a_threshold_choice_changes_only_the_selected_color() {
        let thresholds = Thresholds::new(33, 13).unwrap();
        for (id, warning, critical) in [
            ("warning-threshold:25", 25, 13),
            ("critical-threshold:5", 33, 5),
            ("warning-threshold:decrease", 32, 13),
            ("critical-threshold:increase", 33, 14),
        ] {
            assert_eq!(
                threshold_command(id, thresholds),
                Some(Command::SetThresholds(
                    Thresholds::new(warning, critical).unwrap()
                ))
            );
        }
    }

    #[test]
    fn stale_or_invalid_threshold_choices_cannot_cross_the_bounds() {
        let adjacent = Thresholds::new(20, 19).unwrap();
        for id in [
            "warning-threshold:decrease",
            "warning-threshold:10",
            "critical-threshold:increase",
            "critical-threshold:21",
            "warning-threshold:101",
            "critical-threshold:-1",
            "critical-threshold:5:extra",
            QUIT,
        ] {
            assert_eq!(threshold_command(id, adjacent), None);
        }
        let extremes = Thresholds::new(100, 0).unwrap();
        assert_eq!(
            threshold_command("warning-threshold:increase", extremes),
            None
        );
        assert_eq!(
            threshold_command("critical-threshold:decrease", extremes),
            None
        );
    }
}
