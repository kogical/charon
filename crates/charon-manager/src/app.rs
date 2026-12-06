//! The manager window: state, actions, and the pieces both views share.

mod home;
mod settings_view;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use charon_webclient::graphics::GRAPHICS_OVERRIDES;
use gpui::{
    ClipboardItem, Context, FocusHandle, IntoElement, KeyBinding, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement as _, Render, SharedString, Styled as _, Window, actions, div,
    prelude::*, px,
};

use crate::scroll::SmoothScroll;
use crate::settings::{Settings, parse_place};
use crate::theme;
use crate::widgets::{Glide, display, emblem, meta};

actions!(manager, [Launch, ToggleSettings, CloseSettings]);

/// Key bindings, registered once at start-up.
pub(crate) fn bind_keys(cx: &mut gpui::App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-enter", Launch, None),
        KeyBinding::new("ctrl-,", ToggleSettings, None),
        KeyBinding::new("escape", CloseSettings, None),
    ]);
}

const STATUS_TTL: Duration = Duration::from_secs(4);
const COPIED_TTL: Duration = Duration::from_millis(1500);
const SWITCH_TIME: Duration = Duration::from_millis(170);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Home,
    Settings,
}

/// Settings sections, in scroll order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Section {
    Graphics,
    Client,
    Launch,
}

impl Section {
    const ALL: [Self; 3] = [Self::Graphics, Self::Client, Self::Launch];

    fn title(self) -> &'static str {
        match self {
            Self::Graphics => "Graphics",
            Self::Client => "Client build",
            Self::Launch => "Launch",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Graphics => 0,
            Self::Client => 1,
            Self::Launch => 2,
        }
    }

    fn from_index(ix: usize) -> Self {
        match ix {
            1 => Self::Client,
            2 => Self::Launch,
            _ => Self::Graphics,
        }
    }
}

/// A one-line message shown under the launch console.
#[derive(Debug, Clone)]
enum Status {
    Info(SharedString),
    Error(SharedString),
}

pub(crate) struct Manager {
    settings: Settings,
    settings_path: PathBuf,
    view: View,
    section: Section,
    settings_scroll: SmoothScroll,
    /// A section to bring into view once its layout is known; `true` eases there.
    pending_scroll: Option<bool>,
    root_focus: FocusHandle,
    place_focus: FocusHandle,
    /// Text in the place field while it is being edited.
    place_text: String,
    place_selected_all: bool,
    place_error: Option<SharedString>,
    /// Switches mid-slide, by id.
    switch_glides: HashMap<&'static str, Glide>,
    /// Number of running `charon` child processes started from this window.
    running_clients: usize,
    status: Option<Status>,
    /// Bumped on every new status so an old timer can't clear a newer message.
    status_generation: u64,
    copied_at: Option<Instant>,
}

impl std::fmt::Debug for Manager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Manager")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}

// State changes.
impl Manager {
    pub(crate) fn new(
        initial_view: View,
        initial_section: Section,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let settings_path = Settings::path();
        let settings = Settings::load(&settings_path);
        let root_focus = cx.focus_handle();
        // Actions dispatch from the focused element up, so start with the root focused.
        window.focus(&root_focus, cx);
        Self {
            place_text: settings.place.to_string(),
            place_selected_all: false,
            place_error: None,
            settings,
            settings_path,
            view: initial_view,
            section: initial_section,
            settings_scroll: SmoothScroll::default(),
            pending_scroll: (initial_view == View::Settings
                && initial_section != Section::Graphics)
                .then_some(false),
            root_focus,
            place_focus: cx.focus_handle(),
            switch_glides: HashMap::new(),
            running_clients: 0,
            status: None,
            status_generation: 0,
            copied_at: None,
        }
    }

    /// Saves settings after a change and re-renders.
    fn changed(&mut self, cx: &mut Context<'_, Self>) {
        if let Err(e) = self.settings.save(&self.settings_path) {
            self.set_status(
                Status::Error(format!("Couldn't save settings: {e:#}").into()),
                cx,
            );
        }
        cx.notify();
    }

    fn set_status(&mut self, status: Status, cx: &mut Context<'_, Self>) {
        self.status = Some(status);
        self.status_generation += 1;
        let generation = self.status_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STATUS_TTL).await;
            this.update(cx, |this, cx| {
                if this.status_generation == generation {
                    this.status = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.place_focus.is_focused(window) {
            self.blur_place(window, cx);
        }
        // Within Settings the list glides to the section; coming from Home it opens there.
        self.pending_scroll = Some(self.view == View::Settings);
        self.view = View::Settings;
        self.section = section;
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.place_focus.is_focused(window) {
            self.blur_place(window, cx);
        }
        self.view = View::Home;
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    fn refresh_cache(&mut self, cx: &mut Context<'_, Self>) {
        let before = self.settings.versions.clone();
        let cache = self.settings.cache_dir();
        self.settings.versions.sync_with_cache(&cache);
        if self.settings.versions == before {
            cx.notify();
        } else {
            self.changed(cx);
        }
    }

    fn blur_place(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.place_selected_all = false;
        self.place_error = None;
        if parse_place(&self.place_text).is_none() {
            self.place_text = self.settings.place.to_string();
        }
        window.focus(&self.root_focus, cx);
        cx.notify();
    }

    /// Flips a switch, starting its slide from wherever the knob is now.
    fn flip(&mut self, id: &'static str, was_on: bool) {
        let (x, _) = Glide::value(self.switch_glides.get(id), f32::from(u8::from(was_on)));
        self.switch_glides.insert(id, Glide::start(x, SWITCH_TIME));
    }

    /// Knob position for a switch, keeping frames coming while it moves.
    fn knob(&self, id: &'static str, on: bool, window: &Window) -> f32 {
        let (x, moving) = Glide::value(self.switch_glides.get(id), f32::from(u8::from(on)));
        if moving {
            window.request_animation_frame();
        }
        x
    }

    fn toggle_override(&mut self, id: &'static str, cx: &mut Context<'_, Self>) {
        let on = self.settings.graphics_on(id);
        self.flip(id, on);
        self.settings.set_graphics(id, !on);
        self.changed(cx);
    }

    fn turn_all_overrides_on(&mut self, cx: &mut Context<'_, Self>) {
        for o in GRAPHICS_OVERRIDES {
            if !self.settings.graphics_on(o.id) {
                self.flip(o.id, false);
            }
        }
        self.settings.graphics_off.clear();
        self.changed(cx);
    }

    fn launch(&mut self, cx: &mut Context<'_, Self>) {
        let place = self.settings.place;
        let spawned = std::process::Command::new(charon_bin())
            .args(self.settings.run_args())
            .current_dir(&self.settings.workdir)
            .spawn();
        match spawned {
            Ok(mut child) => {
                self.running_clients += 1;
                self.set_status(Status::Info(format!("Launched place {place}").into()), cx);
                cx.spawn(async move |this, cx| {
                    let exit = cx.background_spawn(async move { child.wait() }).await;
                    this.update(cx, |this, cx| {
                        this.running_clients = this.running_clients.saturating_sub(1);
                        this.refresh_cache(cx);
                        if let Ok(status) = exit
                            && !status.success()
                        {
                            let msg = match status.code() {
                                Some(code) => format!("charon exited with code {code}"),
                                None => "charon terminated unexpectedly".into(),
                            };
                            this.set_status(Status::Error(msg.into()), cx);
                        }
                    })
                    .ok();
                })
                .detach();
            }
            Err(e) => {
                let msg = if e.kind() == std::io::ErrorKind::NotFound {
                    "charon binary not found — run `just build` or check PATH".to_owned()
                } else {
                    format!("Couldn't start charon: {e}")
                };
                self.set_status(Status::Error(msg.into()), cx);
            }
        }
    }

    fn copy_command(&mut self, cx: &mut Context<'_, Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.command_line()));
        self.copied_at = Some(Instant::now());
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_TTL).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
        cx.notify();
    }

    fn command_line(&self) -> String {
        std::iter::once("charon".to_owned())
            .chain(self.settings.run_args())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn has_cookie(&self) -> bool {
        self.settings
            .workdir
            .join(".secrets")
            .join("roblosecurity")
            .is_file()
    }

    fn on_place_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let keystroke = &ev.keystroke;
        self.place_error = None;
        match keystroke.key.as_str() {
            "a" if keystroke.modifiers.control => {
                self.place_selected_all = !self.place_text.is_empty();
                cx.stop_propagation();
                cx.notify();
                return;
            }
            "c" if keystroke.modifiers.control => {
                if !self.place_text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.place_text.clone()));
                }
                cx.stop_propagation();
                return;
            }
            "v" if keystroke.modifiers.control => {
                let pasted = cx.read_from_clipboard().and_then(|c| c.text());
                let Some(id) = pasted.as_deref().and_then(parse_place) else {
                    self.place_error =
                        Some("Clipboard doesn't contain a valid place ID or link".into());
                    cx.stop_propagation();
                    cx.notify();
                    return;
                };
                self.place_text = id.to_string();
                self.place_selected_all = false;
            }
            "backspace" if keystroke.modifiers.control => {
                self.place_text.clear();
                self.place_selected_all = false;
            }
            "backspace" | "delete" => {
                if self.place_selected_all {
                    self.place_text.clear();
                    self.place_selected_all = false;
                } else {
                    self.place_text.pop();
                }
            }
            "enter" | "escape" => {
                self.blur_place(window, cx);
                cx.stop_propagation();
                return;
            }
            k if k.len() == 1
                && k.as_bytes()[0].is_ascii_digit()
                && !keystroke.modifiers.control
                && !keystroke.modifiers.alt =>
            {
                if self.place_selected_all {
                    self.place_text.clear();
                    self.place_selected_all = false;
                }
                if self.place_text.len() < 18 {
                    self.place_text.push_str(k);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        match parse_place(&self.place_text) {
            Some(id) => {
                self.settings.place = id;
                self.changed(cx);
            }
            None => cx.notify(),
        }
    }
}

/// `charon` next to this binary, else whatever is on `PATH`.
fn charon_bin() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let sibling = exe.with_file_name(format!("charon{}", std::env::consts::EXE_SUFFIX));
            sibling.is_file().then_some(sibling)
        })
        .unwrap_or_else(|| PathBuf::from("charon"))
}

pub(crate) fn charon_bin_available() -> bool {
    let bin = charon_bin();
    if bin.is_file() {
        return true;
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    let name = format!("charon{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&path_var).any(|dir| Path::new(&dir).join(&name).is_file())
}

impl Render for Manager {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.view == View::Settings {
            if let Some(animate) = self.pending_scroll {
                if self
                    .settings_scroll
                    .go_to_item(self.section.index(), animate)
                {
                    self.pending_scroll = None;
                } else {
                    window.request_animation_frame();
                }
            }
            self.settings_scroll.apply(window);
            if self.pending_scroll.is_none()
                && let Some(active) = self.settings_scroll.active_item(Section::ALL.len())
            {
                self.section = Section::from_index(active);
            }
        }
        let view = match self.view {
            View::Home => self.home(window, cx).into_any_element(),
            View::Settings => self.settings_view(window, cx).into_any_element(),
        };
        div()
            .track_focus(&self.root_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if this.place_focus.is_focused(window) {
                        this.blur_place(window, cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &Launch, _, cx| this.launch(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleSettings, window, cx| match this.view {
                    View::Home => this.open_settings(this.section, window, cx),
                    View::Settings => this.close_settings(window, cx),
                }),
            )
            .on_action(cx.listener(|this, _: &CloseSettings, window, cx| {
                // Escape leaves the place field first, then the settings view.
                if this.place_focus.is_focused(window) {
                    this.blur_place(window, cx);
                } else if this.view == View::Settings {
                    this.close_settings(window, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::canvas())
            .font_family(theme::SANS)
            .text_sm()
            .text_color(theme::ink())
            .child(view)
    }
}

// Pieces both views use.
impl Manager {
    /// Top bar shared by Home and Settings so toggling feels seamless with zero layout jump.
    fn top_bar<R: IntoElement>(
        subtitle: Option<&'static str>,
        right: R,
    ) -> impl IntoElement + use<R> {
        div()
            .flex_none()
            .h(px(60.))
            .px(theme::GRID)
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme::line())
            .bg(theme::canvas())
            .child(
                div().flex().items_center().gap_3().child(emblem()).child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap_2()
                        .child(display("charon", 21.))
                        .when_some(subtitle, |d, label| {
                            d.child(div().text_color(theme::line_strong()).child("/"))
                                .child(div().text_color(theme::ink_soft()).child(label))
                        })
                        .when(subtitle.is_none(), |d| {
                            d.child(meta(concat!("v", env!("CARGO_PKG_VERSION"))))
                        }),
                ),
            )
            .child(right)
    }

    /// Experience place-ID input: type digits, Ctrl+A, Ctrl+C, or Ctrl+V a full link.
    fn place_field(
        &self,
        id: &'static str,
        compact: bool,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement + use<> {
        let editing = self.place_focus.is_focused(window);
        let has_error = self.place_error.is_some();
        let border = if has_error {
            theme::fault()
        } else if editing {
            theme::cobalt()
        } else if compact {
            theme::line_strong()
        } else {
            theme::line()
        };
        div()
            .id(id)
            .track_focus(&self.place_focus)
            .when(compact, |d| d.w(px(212.)).h(px(36.)).px_3().rounded(px(8.)))
            .when(!compact, |d| d.flex_1().h(px(48.)).px_4().rounded(px(10.)))
            .flex()
            .items_center()
            .bg(theme::well())
            .border_1()
            .border_color(border)
            .font_family(theme::MONO)
            .when(!compact, |d| d.text_size(px(15.)))
            .cursor_text()
            .when(!editing && !has_error, |d| {
                d.hover(|s| s.border_color(theme::ink_muted()))
            })
            .child(if self.place_text.is_empty() {
                div()
                    .text_color(theme::ink_muted())
                    .child("place ID or link")
            } else {
                div()
                    .px(px(2.))
                    .rounded(px(3.))
                    .when(editing && self.place_selected_all, |d| {
                        d.bg(theme::cobalt().alpha(0.28))
                    })
                    .text_color(theme::ink())
                    .child(SharedString::from(self.place_text.clone()))
            })
            .when(editing && !self.place_selected_all, |d| {
                d.child(div().ml(px(1.)).w(px(1.5)).h(px(17.)).bg(theme::cobalt()))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.place_selected_all = false;
                    window.focus(&this.place_focus, cx);
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                this.on_place_key(ev, window, cx);
            }))
    }
}
