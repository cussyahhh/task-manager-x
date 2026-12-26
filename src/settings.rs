//! User preferences, kept in a small `key=value` file under %APPDATA%\TaskManagerX.

use crate::ui::processes::Col;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub dark: bool,
    pub interval_ms: u64,
    pub history_secs: u64,
    pub background: bool,
    pub start_minimized: bool,
    pub minimize_to_tray: bool,
    pub close_to_tray: bool,
    pub always_on_top: bool,
    pub compact: bool,
    /// Overview cards that are hidden, by `ui::overview::Card::key`.
    pub hidden_cards: Vec<String>,
    pub hidden_cols: Vec<Col>,
    pub window: Option<[i32; 4]>,
    pub maximized: bool,
}

pub const INTERVALS: [(u64, &str); 4] = [(500, "0.5 s"), (1000, "1 s"), (2000, "2 s"), (5000, "5 s")];
pub const HISTORIES: [(u64, &str); 4] = [(60, "1 min"), (120, "2 min"), (300, "5 min"), (600, "10 min")];

impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: true,
            interval_ms: 1000,
            history_secs: 60,
            background: false,
            start_minimized: false,
            minimize_to_tray: false,
            close_to_tray: false,
            always_on_top: false,
            compact: false,
            hidden_cards: vec![],
            hidden_cols: Col::HIDDEN_BY_DEFAULT.to_vec(),
            window: None,
            maximized: false,
        }
    }
}

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("TaskManagerX").join("settings.ini"))
}

impl Settings {
    pub fn interval(&self) -> Duration {
        Duration::from_millis(self.interval_ms)
    }

    pub fn history_points(&self) -> usize {
        (self.history_secs * 1000 / self.interval_ms) as usize + 1
    }

    pub fn load() -> Self {
        file().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    /// Written to a temporary file first, so a crash can't leave a half-written one behind.
    pub fn save(&self) -> std::io::Result<()> {
        let Some(f) = file() else { return Ok(()) };
        std::fs::create_dir_all(f.parent().unwrap())?;
        let tmp = f.with_extension("tmp");
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(tmp, f)
    }

    pub fn to_text(&self) -> String {
        let b = |v: bool| if v { "1" } else { "0" };
        let cols = self.hidden_cols.iter().map(|c| c.key()).collect::<Vec<_>>().join(",");
        let win = self.window.map_or(String::new(), |w| w.map(|v| v.to_string()).join(","));
        format!(
            "dark={}\ninterval_ms={}\nhistory_secs={}\nbackground={}\nstart_minimized={}\nminimize_to_tray={}\n\
             close_to_tray={}\nalways_on_top={}\ncompact={}\nhidden_cards={}\nhidden_cols={}\nwindow={}\nmaximized={}\n",
            b(self.dark),
            self.interval_ms,
            self.history_secs,
            b(self.background),
            b(self.start_minimized),
            b(self.minimize_to_tray),
            b(self.close_to_tray),
            b(self.always_on_top),
            b(self.compact),
            self.hidden_cards.join(","),
            cols,
            win,
            b(self.maximized),
        )
    }

    /// Unknown keys and invalid values fall back to the defaults.
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let (k, v) = (k.trim(), v.trim());
            let list = || v.split(',').filter(|x| !x.is_empty());
            let num = |allowed: &[(u64, &str)], old: u64| {
                v.parse().ok().filter(|n| allowed.iter().any(|a| a.0 == *n)).unwrap_or(old)
            };
            match k {
                "dark" => s.dark = v == "1",
                "interval_ms" => s.interval_ms = num(&INTERVALS, s.interval_ms),
                "history_secs" => s.history_secs = num(&HISTORIES, s.history_secs),
                "background" => s.background = v == "1",
                "start_minimized" => s.start_minimized = v == "1",
                "minimize_to_tray" => s.minimize_to_tray = v == "1",
                "close_to_tray" => s.close_to_tray = v == "1",
                "always_on_top" => s.always_on_top = v == "1",
                "compact" => s.compact = v == "1",
                "hidden_cards" => s.hidden_cards = list().map(str::to_owned).collect(),
                "hidden_cols" => s.hidden_cols = list().filter_map(Col::from_key).collect(),
                "window" => {
                    let n: Vec<i32> = list().filter_map(|x| x.parse().ok()).collect();
                    s.window = n.try_into().ok().filter(|w: &[i32; 4]| w[2] >= 300 && w[3] >= 200);
                }
                "maximized" => s.maximized = v == "1",
                _ => {}
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = Settings {
            dark: false,
            interval_ms: 2000,
            history_secs: 300,
            minimize_to_tray: true,
            hidden_cards: vec!["net".into()],
            hidden_cols: vec![Col::Path],
            window: Some([-1900, 20, 1000, 700]),
            ..Default::default()
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
        assert_eq!(Settings::parse(&Settings::default().to_text()), Settings::default());
    }

    #[test]
    fn bad_values_are_ignored() {
        let s = Settings::parse("interval_ms=1\nhistory_secs=x\nwindow=1,2\nnonsense\nfoo=bar");
        assert_eq!(s, Settings::default());
    }
}
