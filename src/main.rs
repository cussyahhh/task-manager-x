#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let mut opt = tmx::host::Options { tray: false, replace: None, page: None };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--tray" => opt.tray = true,
            "--replace" => opt.replace = args.next().and_then(|p| p.parse().ok()),
            "--page" => opt.page = args.next(),
            _ => {}
        }
    }
    tmx::host::run(opt);
}
