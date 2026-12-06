//! charon: desktop app for managing Roblox accounts, settings, client builds, and launching
//! `charon-player`.

mod app;
mod auth;
mod db;
mod paths;
mod pipeline;
mod protocol;
mod readiness;
mod scroll;
mod settings;
mod theme;
mod versions;
mod visualizer;
mod widgets;

use gpui::{App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

fn main() {
    let mut initial_view = app::View::Home;
    let mut initial_section = app::Section::Graphics;
    let mut demo_step: Option<app::DemoStep> = None;
    let mut launch_uri: Option<protocol::LaunchUri> = None;

    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--settings" | "--settings=graphics" => {
                initial_view = app::View::Settings;
                initial_section = app::Section::Graphics;
            }
            "--settings=client" => {
                initial_view = app::View::Settings;
                initial_section = app::Section::Client;
            }
            "--settings=launch" => {
                initial_view = app::View::Settings;
                initial_section = app::Section::Launch;
            }
            "--demo-step=rust" => demo_step = Some(app::DemoStep::Rust),
            "--demo-step=download" => demo_step = Some(app::DemoStep::Download),
            "--demo-step=wasm" => demo_step = Some(app::DemoStep::WasmCompile),
            "--demo-step=shaders" => demo_step = Some(app::DemoStep::Shaders),
            "--demo-step=missing-deps" => demo_step = Some(app::DemoStep::MissingDeps),
            "--demo-step=install" => demo_step = Some(app::DemoStep::InstallReady),
            "--demo-step=update" => demo_step = Some(app::DemoStep::UpdateReady),
            "--demo-step=error" => demo_step = Some(app::DemoStep::Error),
            other => {
                if let Some(parsed) = protocol::LaunchUri::parse(other) {
                    launch_uri = Some(parsed);
                }
            }
        }
    }

    gpui_platform::application()
        .with_assets(theme::BrandAssets)
        .run(move |cx: &mut App| {
            if let Err(e) = theme::load_fonts(cx) {
                eprintln!("charon: bundled fonts failed to load, using system fonts: {e:#}");
            }
            app::bind_keys(cx);
            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    window_min_size: Some(size(px(860.), px(600.))),
                    titlebar: Some(TitlebarOptions {
                        title: Some("Charon".into()),
                        ..Default::default()
                    }),
                    app_id: Some(paths::APP_ID.into()),
                    ..Default::default()
                },
                move |window, cx| {
                    cx.new(|cx| {
                        app::Manager::new(
                            initial_view,
                            initial_section,
                            demo_step,
                            launch_uri,
                            window,
                            cx,
                        )
                    })
                },
            )
            .detach();
            cx.activate(true);
        });
}
