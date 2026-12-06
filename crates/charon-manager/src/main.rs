//! charon-manager: a desktop window for charon's settings (graphics overrides, client build,
//! launch options) that starts `charon run` with them.

mod app;
mod scroll;
mod settings;
mod theme;
mod versions;
mod widgets;

use gpui::{App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};

fn main() {
    let (initial_view, initial_section) = std::env::args()
        .skip(1)
        .find_map(|arg| match arg.as_str() {
            "--settings" | "--settings=graphics" => {
                Some((app::View::Settings, app::Section::Graphics))
            }
            "--settings=client" => Some((app::View::Settings, app::Section::Client)),
            "--settings=launch" => Some((app::View::Settings, app::Section::Launch)),
            _ => None,
        })
        .unwrap_or((app::View::Home, app::Section::Graphics));
    gpui_platform::application().run(move |cx: &mut App| {
        if let Err(e) = theme::load_fonts(cx) {
            eprintln!("charon-manager: bundled fonts failed to load, using system fonts: {e:#}");
        }
        app::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(960.), px(672.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(800.), px(576.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("charon".into()),
                    ..Default::default()
                }),
                app_id: Some("charon-manager".into()),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| app::Manager::new(initial_view, initial_section, window, cx))
            },
        )
        .detach();
        cx.activate(true);
    });
}
