use std::mem::size_of;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP,
    VK_MEDIA_NEXT_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_PREV_TRACK,
};

#[derive(Clone, Copy, Debug)]
pub enum MediaAction {
    Previous,
    PlayPause,
    Next,
}

pub fn send(action: MediaAction) -> Result<(), String> {
    let key = match action {
        MediaAction::Previous => VK_MEDIA_PREV_TRACK,
        MediaAction::PlayPause => VK_MEDIA_PLAY_PAUSE,
        MediaAction::Next => VK_MEDIA_NEXT_TRACK,
    };
    let inputs = [
        keyboard_input(key, KEYBD_EVENT_FLAGS(0)),
        keyboard_input(key, KEYEVENTF_KEYUP),
    ];
    let sent = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err("Windows did not accept the media command.".into());
    }
    Ok(())
}

pub fn monitor() -> Receiver<Result<bool, String>> {
    let (status_tx, status_rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Err(error) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            let _ = status_tx.send(Err(format!(
                "Could not initialize Windows media status: {error}"
            )));
            return;
        }
        let manager = match GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
            .and_then(|operation| operation.get())
        {
            Ok(manager) => manager,
            Err(error) => {
                let _ =
                    status_tx.send(Err(format!("Could not read Windows media status: {error}")));
                unsafe { RoUninitialize() };
                return;
            }
        };
        loop {
            let status = playback_status(&manager);
            if status_tx.send(status).is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        unsafe { RoUninitialize() };
    });
    status_rx
}

fn playback_status(
    manager: &GlobalSystemMediaTransportControlsSessionManager,
) -> Result<bool, String> {
    let sessions = manager
        .GetSessions()
        .map_err(|error| format!("Could not list Windows media sessions: {error}"))?;
    if sessions
        .Size()
        .map_err(|error| format!("Could not list Windows media sessions: {error}"))?
        == 0
    {
        return Ok(false);
    }
    let session = manager
        .GetCurrentSession()
        .map_err(|error| format!("Could not read the active Windows media session: {error}"))?;
    let status = session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .map_err(|error| format!("Could not read Windows playback state: {error}"))?;
    Ok(status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
}

fn keyboard_input(
    key: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY,
    flags: KEYBD_EVENT_FLAGS,
) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: key,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
