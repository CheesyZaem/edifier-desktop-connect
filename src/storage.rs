use std::{fs, path::PathBuf};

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
        let mut result = Self::default();
        for line in data.lines() {
            let fields: Vec<_> = line.split('|').collect();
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
    pub fn save(&self) -> Result<(), String> {
        let path = path();
        fs::create_dir_all(path.parent().ok_or("Invalid local data path")?)
            .map_err(|e| e.to_string())?;
        let mut data = String::new();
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
