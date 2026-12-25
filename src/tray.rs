#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Open,
    Quit,
}

#[cfg(windows)]
pub struct Tray {
    _icon: tray_icon::TrayIcon,
}

#[cfg(not(windows))]
pub struct Tray;

#[cfg(windows)]
pub fn create() -> Result<Tray, String> {
    use tray_icon::{
        menu::{Menu, MenuItem},
        Icon, TrayIconBuilder,
    };

    let menu = Menu::new();
    let open = MenuItem::with_id("open", "Open Edifier Desktop Connect", true, None);
    let quit = MenuItem::with_id("quit", "Exit", true, None);
    menu.append(&open)
        .map_err(|error| format!("Could not create the tray menu: {error}"))?;
    menu.append(&quit)
        .map_err(|error| format!("Could not create the tray menu: {error}"))?;
    let icon = Icon::from_rgba(
        include_bytes!("../assets/edifier-icon.rgba").to_vec(),
        256,
        256,
    )
    .map_err(|error| format!("Could not load the tray icon: {error}"))?;
    let tray = TrayIconBuilder::new()
        .with_tooltip("Edifier Desktop Connect")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .map_err(|error| format!("Could not create the Windows tray icon: {error}"))?;

    Ok(Tray { _icon: tray })
}

#[cfg(not(windows))]
pub fn create() -> Result<Tray, String> {
    Err("The system tray is only supported on Windows.".into())
}

#[cfg(windows)]
pub fn poll_events() -> Vec<Event> {
    use tray_icon::{menu::MenuEvent, MouseButton, MouseButtonState, TrayIconEvent};

    let mut events = Vec::new();
    while let Ok(event) = MenuEvent::receiver().try_recv() {
        match event.id.0.as_str() {
            "open" => events.push(Event::Open),
            "quit" => events.push(Event::Quit),
            _ => {}
        }
    }
    while let Ok(event) = TrayIconEvent::receiver().try_recv() {
        match event {
            TrayIconEvent::DoubleClick { .. }
            | TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => events.push(Event::Open),
            _ => {}
        }
    }
    events
}

#[cfg(not(windows))]
pub fn poll_events() -> Vec<Event> {
    Vec::new()
}

#[cfg(windows)]
pub fn hide_window(raw_handle: u64) -> Result<(), String> {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{ShowWindow, SW_HIDE},
    };

    let handle = HWND(raw_handle as usize as *mut _);
    unsafe {
        let _ = ShowWindow(handle, SW_HIDE);
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn hide_window(_raw_handle: u64) -> Result<(), String> {
    Err("Hiding the window to the system tray is only supported on Windows.".into())
}

#[cfg(windows)]
pub fn show_window(raw_handle: u64) -> Result<(), String> {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_RESTORE},
    };

    let handle = HWND(raw_handle as usize as *mut _);
    unsafe {
        let _ = ShowWindow(handle, SW_RESTORE);
        let _ = SetForegroundWindow(handle);
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn show_window(_raw_handle: u64) -> Result<(), String> {
    Err("Restoring the window from the system tray is only supported on Windows.".into())
}
