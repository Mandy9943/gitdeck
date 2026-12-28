mod app;
mod cli;
mod config;
mod desktop;
mod dictation_service;
mod dictation_ui;
mod docker_service;
mod herdr_service;
mod herdr_watch;
mod highlight;
mod notice_service;
mod session_bus;
mod theme;
mod ui;
mod worker;

pub use gitdeck::git;

use std::fs;
use std::path::PathBuf;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

fn load_system_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    let mono_candidates = [
        "/usr/share/fonts/truetype/ibm-plex/IBMPlexMono-Regular.ttf",
        "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ];
    for candidate in mono_candidates {
        if let Ok(bytes) = fs::read(candidate) {
            fonts
                .font_data
                .insert("system_mono".to_owned(), FontData::from_owned(bytes).into());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "system_mono".to_owned());
            break;
        }
    }

    // Agents draw box and status glyphs (⎿ ✻ ⏺) that common coding fonts lack.
    if let Ok(bytes) = fs::read("/usr/share/fonts/truetype/freefont/FreeMono.ttf") {
        fonts.font_data.insert(
            "symbol_fallback".to_owned(),
            FontData::from_owned(bytes).into(),
        );
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("symbol_fallback".to_owned());
    }

    // The whole UI is monospaced; the default proportional fonts stay as glyph fallbacks.
    let mono = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    for (i, name) in mono.into_iter().enumerate() {
        proportional.retain(|n| n != &name);
        proportional.insert(i, name);
    }

    ctx.set_fonts(fonts);
}

/// Handles `--help`, `--version` and bad arguments, and moves a terminal launch to the
/// background. Returns what to open when GitDeck should run in this process.
fn parse_cli_target() -> Option<cli::Target> {
    let cwd = std::env::current_dir().unwrap_or_default();
    match cli::parse(std::env::args_os().skip(1), &cwd) {
        Ok(cli::Action::Help) => {
            println!("{}", cli::USAGE);
            std::process::exit(0);
        }
        Ok(cli::Action::Version) => {
            println!("gitdeck {}", env!("GITDECK_VERSION"));
            std::process::exit(0);
        }
        Ok(cli::Action::Open { path, wait }) => {
            if !wait && cli::relaunch_detached(path.as_deref()) {
                std::process::exit(0);
            }
            path.as_deref().map(cli::target)
        }
        Err(message) => {
            eprintln!("gitdeck: {message}\n\n{}", cli::USAGE);
            std::process::exit(2);
        }
    }
}

/// `gitdeck --dictate <model-dir>` runs the windowless dictation child instead of the app.
fn run_dictation_child_if_asked() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--dictate")) {
        return;
    }
    let model_dir = args.next().map(PathBuf::from).unwrap_or_default();
    let input = std::io::BufReader::new(std::io::stdin());
    let code = gitdeck::dictation::child::run_child(&model_dir, input, std::io::stdout().lock());
    std::process::exit(code);
}

fn main() -> eframe::Result {
    run_dictation_child_if_asked();
    let cli_target = parse_cli_target();
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: egui::ViewportBuilder::default()
            .with_title("GitDeck")
            .with_app_id("gitdeck")
            .with_inner_size([1440.0, 880.0])
            .with_min_inner_size([900.0, 580.0]),
        ..Default::default()
    };

    eframe::run_native(
        "GitDeck",
        options,
        Box::new(move |cc| {
            load_system_fonts(&cc.egui_ctx);
            Ok(Box::new(app::GitDeckApp::new(cc, cli_target)))
        }),
    )
}
