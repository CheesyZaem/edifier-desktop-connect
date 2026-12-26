use std::{fs, path::PathBuf};

pub const START_MINIMIZED_ARGUMENT: &str = "--start-minimized";

#[derive(Clone, Debug)]
pub struct EqSnapshot {
    pub model: String,
    pub mode: Option<u8>,
    pub gains: Vec<u8>,
}
#[derive(Clone, Debug)]
pub struct EqProfile {
    pub name: String,
    pub model: String,
    pub gains: Vec<u8>,
}
#[derive(Default)]
pub struct UserData {
    pub profiles: Vec<EqProfile>,
    pub undo: Vec<EqSnapshot>,
    pub redo: Vec<EqSnapshot>,
    pub settings: AppSettings,
}

#[derive(Clone, Copy, Debug)]
pub struct AppSettings {
    pub auto_connect: bool,
    pub open_on_startup: bool,
    pub minimize_to_tray: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            auto_connect: true,
            open_on_startup: false,
            minimize_to_tray: false,
        }
    }
}

fn path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Edifier Desktop Connect")
        .join("eq-data.txt")
}
impl UserData {
    pub fn load() -> Self {
        let Ok(data) = fs::read_to_string(path()) else {
            return Self::default();
        };
        parse_data(&data)
    }
    pub fn save(&self) -> Result<(), String> {
        let path = path();
        fs::create_dir_all(path.parent().ok_or("Invalid local data path")?)
            .map_err(|e| e.to_string())?;
        let mut data = String::new();
        data.push_str(&format!(
            "S|{}|{}|{}\n",
            u8::from(self.settings.auto_connect),
            u8::from(self.settings.open_on_startup),
            u8::from(self.settings.minimize_to_tray),
        ));
        for p in &self.profiles {
            data.push_str(&format!(
                "P|{}|{}|{}\n",
                hex(&p.model),
                hex(&p.name),
                fmt_gains(&p.gains)
            ));
        }
        for (kind, stack) in [("U", &self.undo), ("R", &self.redo)] {
            for s in stack {
                data.push_str(&format!(
                    "{kind}|{}|{}|{}\n",
                    hex(&s.model),
                    s.mode.map(|v| v.to_string()).unwrap_or_default(),
                    fmt_gains(&s.gains)
                ));
            }
        }
        fs::write(path, data).map_err(|e| e.to_string())
    }
}

fn parse_data(data: &str) -> UserData {
    let mut result = UserData::default();
    for line in data.lines() {
        let fields: Vec<_> = line.split('|').collect();
        if fields.len() == 4 && fields[0] == "S" {
            result.settings.auto_connect = fields[1] == "1";
            result.settings.open_on_startup = fields[2] == "1";
            result.settings.minimize_to_tray = fields[3] == "1";
            continue;
        }
        if fields.len() != 4 {
            continue;
        }
        let model = unhex(fields[1]);
        let gains = parse_gains(fields[3]);
        match fields[0] {
            "P" if result.profiles.len() < 10 => result.profiles.push(EqProfile {
                name: unhex(fields[2]),
                model,
                gains,
            }),
            "U" | "R" => {
                let snapshot = EqSnapshot {
                    model,
                    mode: fields[2].parse().ok(),
                    gains,
                };
                let stack = if fields[0] == "U" {
                    &mut result.undo
                } else {
                    &mut result.redo
                };
                if stack.len() < 50 {
                    stack.push(snapshot);
                }
            }
            _ => {}
        }
    }
    result
}

#[cfg(windows)]
pub fn set_launch_on_startup(enabled: bool) -> Result<(), String> {
    use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
    use winreg::RegKey;

    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    const APP_VALUE: &str = "Edifier Desktop Connect";

    let current_user = RegKey::predef(HKEY_CURRENT_USER);
    if enabled {
        let (run_key, _) = current_user
            .create_subkey(RUN_KEY)
            .map_err(|error| format!("Could not enable Windows startup: {error}"))?;
        let executable = std::env::current_exe()
            .map_err(|error| format!("Could not locate the application executable: {error}"))?;
        let command = format!("\"{}\" {}", executable.display(), START_MINIMIZED_ARGUMENT);
        run_key
            .set_value(APP_VALUE, &command)
            .map_err(|error| format!("Could not enable Windows startup: {error}"))
    } else {
        let run_key = match current_user.open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE) {
            Ok(key) => key,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(format!("Could not update Windows startup: {error}")),
        };
        match run_key.delete_value(APP_VALUE) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("Could not disable Windows startup: {error}")),
        }
    }
}

#[cfg(not(windows))]
pub fn set_launch_on_startup(_enabled: bool) -> Result<(), String> {
    Err("Launching on startup is only supported on Windows.".into())
}

fn hex(value: &str) -> String {
    value
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn unhex(value: &str) -> String {
    let bytes: Vec<u8> = value
        .as_bytes()
        .chunks_exact(2)
        .filter_map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}
fn fmt_gains(gains: &[u8]) -> String {
    gains
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",")
}
fn parse_gains(value: &str) -> Vec<u8> {
    value.split(',').filter_map(|v| v.parse().ok()).collect()
}

#[cfg(test)]
mod tests {
    use super::parse_data;

    #[test]
    fn persisted_settings_load_alongside_existing_profiles() {
        let data = parse_data("S|0|1|1\nP|4d5235|42617373|1,2,3\n");

        assert!(!data.settings.auto_connect);
        assert!(data.settings.open_on_startup);
        assert!(data.settings.minimize_to_tray);
        assert_eq!(data.profiles.len(), 1);
        assert_eq!(data.profiles[0].name, "Bass");
        assert_eq!(data.profiles[0].model, "MR5");
    }

    #[test]
    fn older_data_keeps_auto_connect_enabled_by_default() {
        let data = parse_data("P|4d5235|42617373|1,2,3\n");

        assert!(data.settings.auto_connect);
        assert!(!data.settings.open_on_startup);
        assert!(!data.settings.minimize_to_tray);
        assert_eq!(data.profiles.len(), 1);
    }
}
