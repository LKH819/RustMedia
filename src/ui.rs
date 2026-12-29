//! The title bar, the controls and the messages, drawn with `egui`. They only say what was asked for: see [`draw`].

use std::time::{Duration, Instant};

use egui::{Align2, Area, Color32, Context, FontId, Id, Order, Pos2, Rect, Response, Role, Sense, Stroke, Ui, Vec2, WidgetInfo, pos2, vec2};

use crate::actions::Action;
use crate::keys::{Combo, On, SHORTCUTS};
use crate::platform::UpdateNews;
use crate::settings::{Category, Choice, Settings, Visitor};
use crate::video::{PlayerState, Track};

/// The title bar's height, in points.
pub const TITLE_HEIGHT: f32 = 36.0;
/// The height of one row of the controls at the bottom, and the space above the first and below the last.
const ROW: f32 = 34.0;
const ROW_SPACE: f32 = 4.0;
/// How wide everything beside the timeline is, from the volume to fullscreen. Its texts and font never change.
const OTHERS_WIDTH: f32 = 232.0;
/// A window narrower than this has the timeline in a row of its own: beside the others there would be too little of it left.
const ONE_ROW_FROM: f32 = 616.0;
/// The title bar and controls stay this long after the mouse stopped.
const STAY: Duration = Duration::from_millis(1500);
/// Then they fade for this long.
const FADE: Duration = Duration::from_millis(200);

/// Behind the title bar and the controls: they have to be readable on any picture.
const SHADE: Color32 = Color32::from_black_alpha(175);
const TEXT: Color32 = Color32::from_gray(235);
const DIM: Color32 = Color32::from_gray(170);
/// Something did not work.
const WRONG: Color32 = Color32::from_rgb(255, 140, 120);
const ACCENT: Color32 = Color32::from_rgb(90, 170, 255);

/// The settings panel, while it is open.
#[derive(Clone, Copy)]
pub struct Panel<'a> {
    pub settings: Settings,
    /// Why the last change could not be saved.
    pub error: Option<&'a str>,
    /// Which tab shows.
    pub category: Category,
    /// The place in [`SHORTCUTS`] of the one that waits for its new key.
    pub catching: Option<usize>,
    /// This copy can look for a newer version.
    pub can_check: bool,
    /// What came of it, once that was asked for.
    pub update: Option<&'a UpdateNews>,
}

/// What there is to say about the open file.
pub struct UiModel<'a> {
    pub name: &'a str,
    /// Its number in the folder, from 1, and how many there are.
    pub position: Option<(usize, usize)>,
    /// An image's size, and how many screen pixels one of its pixels takes.
    pub image: Option<((u32, u32), f32)>,
    pub video: Option<&'a PlayerState>,
    /// There is a picture or a video to turn.
    pub turnable: bool,
    /// How many seconds the buttons beside play and pause go back and forward.
    pub jump: u8,
    pub error: Option<&'a str>,
    pub settings: Option<Panel<'a>>,
    /// This copy can be chosen in the system's list of default apps.
    pub can_be_default: bool,
    /// There is no window's edge or title to use, but a whole screen.
    pub fullscreen: bool,
    /// Of the title bar and controls. Messages always show.
    pub opacity: f32,
}

/// When the title bar and controls show.
#[derive(Clone, Copy, Debug, Default)]
pub struct AutoHide {
    moved: Option<Instant>,
}

impl AutoHide {
    /// The mouse moved, or something else happened that the controls should show.
    pub fn moved(&mut self, now: Instant) {
        self.moved = Some(now);
    }

    /// The mouse left the window: they go now.
    pub fn left(&mut self, now: Instant) {
        self.moved = self.moved.map(|moved| moved.min(now.checked_sub(STAY).unwrap_or(moved)));
    }

    /// From 0 to 1. `held`: they are in use, so they stay.
    pub fn opacity(&self, now: Instant, held: bool) -> f32 {
        let Some(moved) = self.moved else { return if held { 1.0 } else { 0.0 } };
        let faded = now.saturating_duration_since(moved).saturating_sub(STAY);
        if held { 1.0 } else { 1.0 - (faded.as_secs_f32() / FADE.as_secs_f32()).min(1.0) }
    }

    /// When the opacity changes next. `None` once nothing more will happen by itself.
    pub fn next_change(&self, now: Instant) -> Option<Instant> {
        let fade = self.moved? + STAY;
        if now < fade {
            Some(fade)
        } else {
            (now < fade + FADE).then_some(now)
        }
    }
}

/// A time as people write it: 0:00, 12:04, 1:02:05.
pub fn format_time(seconds: f64) -> String {
    // (what is not a number becomes 0)
    let seconds = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// Draws everything, and returns what was asked for with the mouse.
pub fn draw(ctx: &Context, model: &UiModel) -> Vec<Action> {
    let mut actions = Vec::new();
    ctx.data_mut(|data| data.remove::<Rect>(Id::unique("volume")));
    let screen = ctx.content_rect();
    if let Some(error) = model.error {
        message(ctx, screen, model.name, error);
    } else if model.name.is_empty() {
        message(ctx, screen, "RustMedia", "Drop an image or a video here to open it");
        if model.can_be_default {
            let place = screen.center() + vec2(0.0, 58.0);
            Area::new(Id::unique("start")).order(Order::Middle).pivot(Align2::CENTER_CENTER).fixed_pos(place).show(ctx, |ui| {
                default_apps(ui, &mut actions);
            });
        }
    }
    if model.opacity > 0.0 {
        title_bar(ctx, screen, model, &mut actions);
        if let Some(video) = model.video {
            controls(ctx, screen, model, video, &mut actions);
        }
    }
    if let Some(panel) = &model.settings {
        settings_panel(ctx, screen, panel, model, &mut actions);
    }
    actions
}

/// A headline with an explanation below it, in the middle of the window.
fn message(ctx: &Context, screen: Rect, headline: &str, text: &str) {
    Area::new(Id::unique("message")).order(Order::Middle).interactable(false).fixed_pos(screen.min).show(ctx, |ui| {
        let width = (screen.width() - 48.0).clamp(100.0, 640.0);
        let layout = |size: f32, text: &str, color| {
            let mut job = egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(size), color, width);
            job.halign = egui::Align::Center;
            // (a name without spaces has to break somewhere too)
            job.wrap.break_anywhere = !text.contains(' ');
            ui.painter().layout_job(job)
        };
        let (headline, text) = (layout(18.0, headline, TEXT), layout(14.0, text, DIM));
        let top = screen.center().y - (headline.size().y + 10.0 + text.size().y) / 2.0;
        let below = top + headline.size().y + 10.0;
        ui.painter().galley(pos2(screen.center().x, top), headline, TEXT);
        ui.painter().galley(pos2(screen.center().x, below), text, DIM);
    });
}

fn title_bar(ctx: &Context, screen: Rect, model: &UiModel, actions: &mut Vec<Action>) {
    // Not interactable: between the buttons, a press goes through to the window, which moves with it.
    let bar = Rect::from_min_size(screen.min, vec2(screen.width(), TITLE_HEIGHT));
    let count = if model.turnable { 5.0 } else { 4.0 };
    let buttons = Rect::from_min_max(pos2(bar.right() - count * 46.0, bar.top()), bar.max);
    Area::new(Id::unique("title")).order(Order::Middle).interactable(false).fixed_pos(bar.min).show(ctx, |ui| {
        ui.set_opacity(model.opacity);
        let painter = ui.painter();
        painter.rect_filled(bar, 0.0, SHADE);
        let about = details(model);
        let about = painter.layout_no_wrap(about, FontId::proportional(13.0), DIM);
        let room = (buttons.left() - 12.0 - about.size().x - 16.0 - bar.left() - 12.0).max(40.0);
        let mut name = egui::text::LayoutJob::simple_singleline(model.name.to_owned(), FontId::proportional(14.0), TEXT);
        name.wrap = egui::text::TextWrapping::truncate_at_width(room);
        let name = painter.layout_job(name);
        let middle = |height: f32| bar.center().y - height / 2.0;
        let after = bar.left() + 12.0 + name.size().x + 16.0;
        painter.galley(pos2(bar.left() + 12.0, middle(name.size().y)), name, TEXT);
        if after + about.size().x < buttons.left() {
            painter.galley(pos2(after, middle(about.size().y)), about, DIM);
        }
    });
    Area::new(Id::unique("window buttons")).order(Order::Foreground).fixed_pos(buttons.min).show(ctx, |ui| {
        ui.set_opacity(model.opacity);
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.horizontal(|ui| {
            let size = vec2(46.0, TITLE_HEIGHT);
            if model.turnable && icon(ui, "Rotate right", size, |ui, r, stroke| round_arrow(ui, r.center() + vec2(0.0, 0.5), 6.0, 1.0, stroke)) {
                actions.push(Action::Rotate(1));
            }
            if icon(ui, "Settings", size, gear) {
                actions.push(Action::ToggleSettings);
            }
            if icon(ui, "Minimize", size, dash) {
                actions.push(Action::Minimize);
            }
            if model.fullscreen {
                if icon(ui, "Leave fullscreen", size, arrows(false)) {
                    actions.push(Action::ToggleFullscreen);
                }
            } else if icon(ui, "Maximize", size, |ui, r, stroke| _ = ui.painter().rect_stroke(r, 0.0, stroke, egui::StrokeKind::Middle)) {
                actions.push(Action::ToggleMaximize);
            }
            if icon(ui, "Close", size, cross) {
                actions.push(Action::Close);
            }
        });
    });
}

/// The rows of the panel's open tab.
struct Rows<'a> {
    ui: &'a mut Ui,
    /// See [`Panel::catching`].
    catching: Option<usize>,
    actions: &'a mut Vec<Action>,
    /// The heading that the last shortcut was under.
    under: Option<On>,
}

impl Visitor for Rows<'_> {
    fn setting<T: Choice>(&mut self, key: &str, name: &str, offered: &[T], value: &mut T) {
        let label = self.ui.label(egui::RichText::new(name).size(14.0).color(TEXT));
        let list = egui::ComboBox::from_id_salt(key).width(190.0).height(260.0);
        let list = list.selected_text(egui::RichText::new(value.label()).size(14.0)).show_ui(self.ui, |ui| {
            for choice in offered {
                ui.selectable_value(value, *choice, egui::RichText::new(choice.label()).size(14.0));
            }
        });
        list.response.labelled_by(label.id);
        self.ui.end_row();
    }

    /// The new key does not come from here: the window gets the keys.
    fn shortcut(&mut self, at: usize, combo: &mut Option<Combo>) {
        let shortcut = &SHORTCUTS[at];
        if self.under.replace(shortcut.on) != Some(shortcut.on) {
            self.ui.label(egui::RichText::new(shortcut.on.label()).size(13.0).color(DIM));
            self.ui.end_row();
        }
        self.ui.label(egui::RichText::new(shortcut.name).size(14.0).color(TEXT));
        let waits = self.catching == Some(at);
        let text = if waits { "Press a key…".to_owned() } else { combo.map_or_else(|| "None".to_owned(), Combo::label) };
        let button = egui::Button::new(egui::RichText::new(&text).size(14.0)).truncate().min_size(vec2(160.0, 20.0)).selected(waits);
        let response = self.ui.add(button);
        // (a screen reader says what the key is for, too)
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{}: {text}", shortcut.name)));
        if response.clicked() {
            self.actions.push(Action::CatchKey((!waits).then_some(at)));
        }
        self.ui.end_row();
    }
}

/// The panel with everything that can be set, and an open video's tracks. It is above the controls, whose layer is below this one's.
fn settings_panel(ctx: &Context, screen: Rect, panel: &Panel, model: &UiModel, actions: &mut Vec<Action>) {
    let mut wanted = panel.settings;
    // At the right, below its button, and never higher than the window.
    let width = 340.0_f32.min(screen.width() - 16.0);
    let place = pos2(screen.right() - width - 8.0, screen.top() + TITLE_HEIGHT + 4.0);
    let height = (screen.bottom() - place.y - 8.0).max(60.0);
    let area = Area::new(Id::unique("settings")).order(Order::Foreground).fixed_pos(place).constrain(false);
    area.default_size(vec2(width, height)).show(ctx, |ui| {
        // (egui gives it the size it had, and a tab that is longer than the last one would have to be scrolled)
        ui.set_max_size(vec2(width, height));
        let frame = egui::Frame::new().fill(Color32::from_gray(32)).stroke(Stroke::new(1.0, Color32::from_gray(70))).corner_radius(6.0);
        frame.inner_margin(12.0).show(ui, |ui| {
            ui.set_width(width - 26.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Settings").size(16.0).color(TEXT));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon(ui, "Close settings", vec2(28.0, 24.0), cross) {
                        actions.push(Action::ToggleSettings);
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                for category in Category::ALL {
                    if ui.selectable_label(panel.category == category, egui::RichText::new(category.label()).size(14.0)).clicked() {
                        actions.push(Action::ShowCategory(category));
                    }
                }
            });
            ui.add_space(8.0);
            // (each tab stays where it was scrolled to)
            let list = egui::ScrollArea::vertical().id_salt(panel.category.label());
            list.max_height((height - 96.0).max(40.0)).show(ui, |ui| {
                ui.set_width(width - 26.0);
                if panel.category == Category::Keys {
                    let help = "Click a key, then press the new one. Esc cancels, Backspace leaves it without a key.";
                    ui.label(egui::RichText::new(help).size(13.0).color(DIM));
                    ui.add_space(6.0);
                }
                egui::Grid::new(("settings rows", panel.category.label())).num_columns(2).spacing(vec2(16.0, 8.0)).show(ui, |ui| {
                    if let Some(video) = model.video.filter(|_| panel.category == Category::Playback) {
                        let audio = |track: Option<i64>| track.map(Action::SelectAudio);
                        tracks(ui, "Audio", &video.audio, false, audio, actions);
                        tracks(ui, "Subtitles", &video.subtitles, true, |track| Some(Action::SelectSubtitle(track)), actions);
                        // (these are this video's. What is below is kept, for every file)
                        ui.end_row();
                    }
                    wanted.visit(panel.category, &mut Rows { ui, catching: panel.catching, actions: &mut *actions, under: None });
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button(egui::RichText::new("Reset to defaults").size(14.0)).clicked() {
                        // (only this tab: who resets the mouse keeps the keys)
                        wanted.reset(panel.category);
                    }
                    if model.can_be_default && panel.category == Category::General {
                        default_apps(ui, actions);
                    }
                });
                if let Some(error) = panel.error {
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new(format!("Not saved: {error}")).size(13.0).color(WRONG));
                }
                if panel.category == Category::General {
                    ui.add_space(12.0);
                    version(ui, panel, actions);
                }
            });
        });
    });
    if wanted != panel.settings {
        actions.push(Action::ChangeSettings(wanted));
    }
}

/// The button that leads to the system's page, where the person makes this the program for photos and videos.
fn default_apps(ui: &mut Ui, actions: &mut Vec<Action>) {
    if ui.button(egui::RichText::new("Choose default apps").size(14.0)).clicked() {
        actions.push(Action::ChooseDefaultApps);
    }
}

/// Which version this is, the button that looks for a newer one, and what came of it.
fn version(ui: &mut Ui, panel: &Panel, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(concat!("Version ", env!("CARGO_PKG_VERSION"))).size(14.0).color(TEXT));
        let button = egui::Button::new(egui::RichText::new("Check for updates").size(14.0));
        let busy = panel.update.is_some_and(UpdateNews::is_busy);
        if panel.can_check && ui.add_enabled(!busy, button).clicked() {
            actions.push(Action::CheckForUpdates);
        }
    });
    let Some(news) = panel.update else { return };
    let (text, color) = match news {
        UpdateNews::Checking => ("Checking…".to_owned(), DIM),
        UpdateNews::Newest => ("You have the newest version.".to_owned(), DIM),
        UpdateNews::Downloading(version) => (format!("Downloading {version}…"), DIM),
        UpdateNews::Ready(version) => (format!("{version} is ready. It installs after you close RustMedia."), DIM),
        UpdateNews::Failed(why) => (why.clone(), WRONG),
    };
    ui.label(egui::RichText::new(text).size(13.0).color(color));
}

/// What stands beside the name: 6000 x 4000, 38%, 12 / 340.
fn details(model: &UiModel) -> String {
    let mut parts = Vec::new();
    if let Some(((w, h), scale)) = model.image {
        parts.push(format!("{w} x {h}"));
        parts.push(format!("{:.0}%", scale * 100.0));
    }
    if let Some((number, count)) = model.position {
        parts.push(format!("{number} / {count}"));
    }
    parts.join("   ")
}

fn controls(ctx: &Context, screen: Rect, model: &UiModel, video: &PlayerState, actions: &mut Vec<Action>) {
    let one_row = screen.width() >= ONE_ROW_FROM;
    let height = if one_row { ROW } else { 2.0 * ROW } + 2.0 * ROW_SPACE;
    let bar = Rect::from_min_max(pos2(screen.left(), screen.bottom() - height), screen.max);
    // (egui moves an area up whose size it does not know yet. This one's is known, and the picture above it has to stay free)
    let area = Area::new(Id::unique("controls")).order(Order::Middle).fixed_pos(bar.min).constrain(false).default_size(bar.size());
    area.show(ctx, |ui| {
        ui.set_opacity(model.opacity);
        // The whole bar is the controls': a click beside a button does not pause.
        ui.allocate_rect(bar, Sense::click_and_drag());
        ui.painter().rect_filled(bar, 0.0, SHADE);
        ui.spacing_mut().item_spacing = vec2(4.0, 0.0);

        let inside = bar.shrink2(vec2(8.0, ROW_SPACE));
        let (first, others) = if one_row {
            inside.split_left_right_at_x(inside.right() - OTHERS_WIDTH)
        } else {
            inside.split_top_bottom_at_y(inside.top() + ROW)
        };
        let builder = |rect| egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center));
        ui.scope_builder(builder(first), |ui| {
            jump(ui, model.jump, -1, actions);
            play(ui, video, actions);
            jump(ui, model.jump, 1, actions);
            timeline(ui, video, actions);
        });
        ui.scope_builder(builder(others), |ui| {
            volume(ui, video, actions);
            ui.add_space(8.0);
            speed(ui, video, actions);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let name = if model.fullscreen { "Leave fullscreen" } else { "Fullscreen" };
                if icon(ui, name, vec2(34.0, 34.0), arrows(!model.fullscreen)) {
                    actions.push(Action::ToggleFullscreen);
                }
            });
        });
    });
}

/// The button that goes back or forward: a round arrow that way, with the seconds in it.
fn jump(ui: &mut Ui, seconds: u8, way: i32, actions: &mut Vec<Action>) {
    let name = format!("{} {seconds} seconds", if way > 0 { "Forward" } else { "Back" });
    let paint = |ui: &Ui, r: Rect, stroke: Stroke| {
        let middle = r.center() + vec2(0.0, 1.5);
        round_arrow(ui, middle, 9.0, way as f32, stroke);
        ui.painter().text(middle, Align2::CENTER_CENTER, seconds, FontId::proportional(9.5), stroke.color);
    };
    if icon(ui, &name, vec2(34.0, 34.0), paint) {
        actions.push(Action::Jump(way));
    }
}

fn play(ui: &mut Ui, video: &PlayerState, actions: &mut Vec<Action>) {
    let (name, playing) = if video.playing { ("Pause", true) } else { ("Play", false) };
    let paint = |ui: &Ui, r: Rect, stroke: Stroke| {
        if playing {
            let half = vec2(r.width() * 0.32, r.height());
            ui.painter().rect_filled(Rect::from_min_size(r.min, half), 1.0, stroke.color);
            ui.painter().rect_filled(Rect::from_min_size(pos2(r.right() - half.x, r.top()), half), 1.0, stroke.color);
        } else {
            let corners = vec![r.left_top(), pos2(r.right(), r.center().y), r.left_bottom()];
            ui.painter().add(egui::Shape::convex_polygon(corners, stroke.color, Stroke::NONE));
        }
    };
    if icon(ui, name, vec2(34.0, 34.0), paint) {
        actions.push(Action::TogglePlay);
    }
}

fn timeline(ui: &mut Ui, video: &PlayerState, actions: &mut Vec<Action>) {
    let times = format!("{} / {}", format_time(video.position), format_time(video.duration));
    let times = ui.painter().layout_no_wrap(times, FontId::proportional(13.0), TEXT);
    let width = (ui.available_width() - times.size().x - 20.0).max(40.0);
    let done = if video.duration > 0.0 { (video.position / video.duration) as f32 } else { 0.0 };
    let (response, wanted) = slider(ui, "Timeline", width, done);
    // While it is dragged, key frames are close enough and quick. Where it is let go, the exact frame counts.
    if let Some(wanted) = wanted.filter(|_| video.duration > 0.0) {
        let exact = response.drag_stopped() || response.clicked();
        actions.push(Action::SeekTo { seconds: f64::from(wanted) * video.duration, exact });
    }
    let (rect, _) = ui.allocate_exact_size(vec2(times.size().x + 12.0, 34.0), Sense::hover());
    let at = Align2::RIGHT_CENTER.align_size_within_rect(times.size(), rect).min;
    ui.painter().galley(at, times, TEXT);
}

/// Where the speaker and the percentage beside it were last drawn, if they were. The wheel changes the volume there.
pub fn volume_place(ctx: &Context) -> Option<Rect> {
    ctx.data(|data| data.get_temp(Id::unique("volume")))
}

fn volume(ui: &mut Ui, video: &PlayerState, actions: &mut Vec<Action>) {
    let silent = video.muted || video.volume <= 0.0;
    let speaker = |ui: &Ui, r: Rect, stroke: Stroke| {
        let at = |x: f32, y: f32| pos2(r.left() + x * r.width(), r.top() + y * r.height());
        let painter = ui.painter();
        painter.rect_filled(Rect::from_min_max(at(0.0, 0.32), at(0.25, 0.68)), 0.0, stroke.color);
        painter.add(egui::Shape::convex_polygon(vec![at(0.2, 0.32), at(0.52, 0.05), at(0.52, 0.95), at(0.2, 0.68)], stroke.color, Stroke::NONE));
        if silent {
            painter.line_segment([at(0.68, 0.32), at(1.0, 0.68)], stroke);
            painter.line_segment([at(1.0, 0.32), at(0.68, 0.68)], stroke);
        } else {
            painter.line_segment([at(0.7, 0.35), at(0.7, 0.65)], stroke);
            painter.line_segment([at(0.92, 0.2), at(0.92, 0.8)], stroke);
        }
    };
    if icon(ui, if video.muted { "Unmute" } else { "Mute" }, vec2(34.0, 34.0), speaker) {
        actions.push(Action::ToggleMute);
    }
    let (rect, _) = ui.allocate_exact_size(vec2(40.0, ROW), Sense::hover());
    // (the speaker is part of it, and so is the bar's edge: a little beside it the wheel would open another file)
    let place = Rect::from_min_max(pos2(rect.left() - 38.0, rect.top()), rect.max).expand2(vec2(0.0, ROW_SPACE));
    ui.data_mut(|data| data.insert_temp(Id::unique("volume"), place));
    let response = ui.interact(place, Id::unique("volume"), Sense::hover());
    response.widget_info(|| WidgetInfo::slider(true, video.volume, "Volume"));
    if response.contains_pointer() {
        ui.painter().rect_filled(rect, 0.0, Color32::from_white_alpha(30));
    }
    // (while the sound is off, this is how loud it will be)
    let color = if video.muted { DIM.gamma_multiply(0.6) } else { TEXT };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, format!("{:.0}%", video.volume), FontId::proportional(13.0), color);
}

fn speed(ui: &mut Ui, video: &PlayerState, actions: &mut Vec<Action>) {
    let size = vec2(24.0, 34.0);
    if icon(ui, "Slower", size, dash) {
        actions.push(Action::Slower);
    }
    let (rect, response) = ui.allocate_exact_size(vec2(40.0, 34.0), Sense::hover());
    let text = format!("{}x", video.speed);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, &text, FontId::proportional(13.0), TEXT);
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("Speed {text}")));
    let plus = |ui: &Ui, r: Rect, stroke| {
        ui.painter().hline(r.x_range(), r.center().y, stroke);
        ui.painter().vline(r.center().x, r.y_range(), stroke);
    };
    if icon(ui, "Faster", size, plus) {
        actions.push(Action::Faster);
    }
}

/// A row of the panel with a list of the video's tracks. `off`: none is a choice too.
fn tracks(ui: &mut Ui, name: &str, tracks: &[Track], off: bool, action: impl Fn(Option<i64>) -> Option<Action>, actions: &mut Vec<Action>) {
    let text = |text: &str| egui::RichText::new(text).size(14.0);
    let label = ui.label(text(name).color(TEXT));
    let selected = tracks.iter().find(|track| track.selected);
    let shown = selected.map_or(if tracks.is_empty() { "None" } else { "Off" }, |track| &track.title);
    ui.add_enabled_ui(!tracks.is_empty(), |ui| {
        let list = egui::ComboBox::from_id_salt(("tracks", name)).width(190.0).height(260.0).truncate();
        let list = list.selected_text(text(shown)).show_ui(ui, |ui| {
            let none = off.then_some((None, "Off", selected.is_none()));
            let all = tracks.iter().map(|track| (Some(track.id), track.title.as_str(), track.selected));
            for (id, title, selected) in none.into_iter().chain(all) {
                if ui.selectable_label(selected, text(title)).clicked() {
                    actions.extend(action(id));
                }
            }
        });
        list.response.labelled_by(label.id);
    });
    ui.end_row();
}

/// A button with a drawing on it, which gets the place and the line to draw with. True when it was clicked.
fn icon(ui: &mut Ui, name: &str, size: Vec2, paint: impl FnOnce(&Ui, Rect, Stroke)) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    if response.hovered() {
        let color = if name == "Close" { Color32::from_rgb(200, 40, 40) } else { Color32::from_white_alpha(30) };
        ui.painter().rect_filled(rect, 0.0, color);
    }
    let side = if size.x < 30.0 { 9.0 } else { 12.0 };
    paint(ui, Rect::from_center_size(rect.center(), Vec2::splat(side)), Stroke::new(1.5, TEXT));
    response.clicked()
}

/// A horizontal line, for an icon.
fn dash(ui: &Ui, r: Rect, stroke: Stroke) {
    ui.painter().hline(r.x_range(), r.center().y, stroke);
}

/// An arrow round a place, clockwise when `way` is 1 and the other way when it is -1.
fn round_arrow(ui: &Ui, middle: Pos2, radius: f32, way: f32, stroke: Stroke) {
    // (from the side round the bottom to the top, where its head is. The other way is the mirror image)
    let line = (0..=24).map(|step| {
        let (sin, cos) = ((0.2 + 0.8 * step as f32 / 24.0) * std::f32::consts::TAU).sin_cos();
        middle + radius * vec2(way * sin, -cos)
    });
    ui.painter().add(egui::Shape::line(line.collect(), stroke));
    let (top, side) = (middle - vec2(0.0, radius), radius.min(8.0) / 2.0);
    let head = vec![top - vec2(0.0, side), top + vec2(way * side * 1.5, 0.0), top + vec2(0.0, side)];
    ui.painter().add(egui::Shape::convex_polygon(head, stroke.color, Stroke::NONE));
}

fn cross(ui: &Ui, r: Rect, stroke: Stroke) {
    ui.painter().line_segment([r.left_top(), r.right_bottom()], stroke);
    ui.painter().line_segment([r.right_top(), r.left_bottom()], stroke);
}

fn gear(ui: &Ui, r: Rect, stroke: Stroke) {
    let (middle, radius) = (r.center(), r.width() / 2.0);
    ui.painter().circle_stroke(middle, radius * 0.68, stroke);
    ui.painter().circle_filled(middle, radius * 0.22, stroke.color);
    for tooth in 0..8 {
        let way = Vec2::angled(tooth as f32 * std::f32::consts::TAU / 8.0);
        ui.painter().line_segment([middle + way * radius * 0.75, middle + way * radius * 1.15], Stroke::new(2.2, stroke.color));
    }
}

/// Two arrows on a diagonal: apart to fill the screen, or together to leave it.
fn arrows(apart: bool) -> impl Fn(&Ui, Rect, Stroke) {
    move |ui, r, stroke| {
        for (corner, sign) in [(r.right_top(), vec2(-1.0, 1.0)), (r.left_bottom(), vec2(1.0, -1.0))] {
            let inner = corner + sign * 4.5;
            let (tip, back) = if apart { (corner, sign) } else { (inner, -sign) };
            ui.painter().line_segment([corner, inner], stroke);
            ui.painter().line_segment([tip, tip + vec2(back.x * 4.0, 0.0)], stroke);
            ui.painter().line_segment([tip, tip + vec2(0.0, back.y * 4.0)], stroke);
        }
    }
}

/// A line with a knob, from 0 to 1. Returns where it was put, while the mouse has it.
fn slider(ui: &mut Ui, name: &str, width: f32, value: f32) -> (Response, Option<f32>) {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click_and_drag());
    let line = Rect::from_center_size(rect.center(), vec2(width - 12.0, 4.0));
    let at = |pointer: Pos2| ((pointer.x - line.left()) / line.width()).clamp(0.0, 1.0);
    let used = response.is_pointer_button_down_on() || response.drag_stopped() || response.clicked();
    let wanted = response.interact_pointer_pos().filter(|_| used).map(at);
    // (it shows where the mouse has it, not where the video has got to)
    let shown = wanted.unwrap_or(value).clamp(0.0, 1.0);
    response.widget_info(|| WidgetInfo::slider(true, f64::from(shown), name));
    let knob = pos2(line.left() + shown * line.width(), line.center().y);
    let painter = ui.painter();
    painter.rect_filled(line, 2.0, Color32::from_white_alpha(70));
    painter.rect_filled(Rect::from_min_max(line.min, pos2(knob.x, line.bottom())), 2.0, ACCENT);
    painter.circle_filled(knob, if response.hovered() || used { 7.0 } else { 5.5 }, TEXT);
    (response, wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_as_people_write_them() {
        for (seconds, text) in [(0.0, "0:00"), (724.0, "12:04"), (3725.0, "1:02:05"), (f64::NAN, "0:00"), (-3.0, "0:00"), (59.99, "0:59")] {
            assert_eq!(format_time(seconds), text);
        }
    }

    #[test]
    fn the_controls_go_when_the_mouse_rests() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut hide = AutoHide::default();
        assert_eq!((hide.opacity(start, false), hide.next_change(start)), (0.0, None));
        hide.moved(start);
        assert_eq!(hide.opacity(at(1400), false), 1.0);
        assert_eq!(hide.next_change(at(1400)), Some(at(1500)));
        let fading = hide.opacity(at(1600), false);
        assert!(fading > 0.0 && fading < 1.0, "{fading}");
        assert!(hide.next_change(at(1600)).is_some());
        assert_eq!(hide.opacity(at(1800), false), 0.0);
        assert_eq!(hide.next_change(at(1800)), None);
        assert_eq!(hide.opacity(at(10_000), true), 1.0);
    }

    fn model<'a>(video: Option<&'a PlayerState>) -> UiModel<'a> {
        let image = video.is_none().then_some(((6000, 4000), 0.38));
        UiModel { name: "a file", position: Some((12, 340)), image, video, turnable: true, jump: 60, error: None, settings: None, can_be_default: false, fullscreen: false, opacity: 1.0 }
    }

    /// The settings' panel, with this tab open.
    fn panel<'a>(category: Category, settings: Settings) -> Option<Panel<'a>> {
        Some(Panel { settings, error: None, category, catching: None, can_check: false, update: None })
    }

    /// Draws twice, as egui needs to know its layout, and returns the names a screen reader gets, with the actions.
    fn run(ctx: &Context, model: &UiModel, events: Vec<egui::Event>) -> (Vec<(String, Rect)>, Vec<Action>) {
        run_in(vec2(800.0, 600.0), ctx, model, events)
    }

    /// The same, in a window of this size.
    fn run_in(size: Vec2, ctx: &Context, model: &UiModel, events: Vec<egui::Event>) -> (Vec<(String, Rect)>, Vec<Action>) {
        ctx.enable_accesskit();
        let mut result = (Vec::new(), Vec::new());
        for events in [Vec::new(), events] {
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, size));
            let mut output = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| result.1 = draw(ui.ctx(), model));
            let nodes = output.platform_output.accesskit_update.take().unwrap().nodes;
            result.0 = nodes
                .iter()
                .filter_map(|(_, node)| {
                    let bounds = node.bounds()?;
                    let rect = Rect::from_min_max(pos2(bounds.x0 as f32, bounds.y0 as f32), pos2(bounds.x1 as f32, bounds.y1 as f32));
                    Some((node.label().or(node.value())?.to_owned(), rect))
                })
                .collect();
            output.drop_without_applying_deltas();
        }
        result
    }

    /// The events of a click in the middle of the control with this name.
    fn click(names: &[(String, Rect)], name: &str) -> Vec<egui::Event> {
        let pos = names.iter().find(|(other, _)| other == name).unwrap_or_else(|| panic!("no {name}: {names:?}")).1.center();
        let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    }

    #[test]
    fn an_image_has_no_video_controls() {
        let (names, _) = run(&Context::default(), &model(None), Vec::new());
        let has = |name: &str| names.iter().any(|(other, _)| other == name);
        assert!(has("Close") && has("Minimize") && has("Maximize"), "{names:?}");
        assert!(!has("Play") && !has("Pause") && !has("Timeline") && !has("Volume"), "{names:?}");
        assert_eq!(details(&model(None)), "6000 x 4000   38%   12 / 340");
    }

    #[test]
    fn a_video_has_all_its_controls_and_they_work() {
        let video = PlayerState { duration: 100.0, ..PlayerState::default() };
        let ctx = Context::default();
        let (names, _) = run(&ctx, &model(Some(&video)), Vec::new());
        for name in ["Back 60 seconds", "Play", "Forward 60 seconds", "Timeline", "Mute", "Volume", "Slower", "Faster", "Fullscreen"] {
            assert!(names.iter().any(|(other, _)| other == name), "no {name}: {names:?}");
        }
        for (name, action) in [
            ("Back 60 seconds", Action::Jump(-1)),
            ("Play", Action::TogglePlay),
            ("Forward 60 seconds", Action::Jump(1)),
            ("Mute", Action::ToggleMute),
            ("Faster", Action::Faster),
            ("Fullscreen", Action::ToggleFullscreen),
            ("Close", Action::Close),
        ] {
            assert_eq!(run(&ctx, &model(Some(&video)), click(&names, name)).1, [action], "{name}");
        }
        let (_, actions) = run(&ctx, &model(Some(&video)), click(&names, "Timeline"));
        let [Action::SeekTo { seconds, exact: true }] = actions[..] else { panic!("{actions:?}") };
        assert!((seconds - 50.0).abs() < 1.0, "{seconds}");
    }

    #[test]
    fn the_panel_has_an_open_videos_tracks() {
        let track = |id, title: &str, selected| Track { id, title: title.into(), selected };
        let video = PlayerState { audio: vec![track(1, "Japanese", true), track(2, "French", false)], subtitles: vec![track(7, "English", true)], ..PlayerState::default() };
        // (so that Off is only in the subtitles' list)
        let settings = Settings { repeat: crate::settings::Switch::On, ..Settings::default() };
        let open = |video| UiModel { settings: panel(Category::Playback, settings), ..model(video) };
        for (list, choice, action) in [
            ("Japanese", "French", Action::SelectAudio(2)),
            ("English", "Off", Action::SelectSubtitle(None)),
        ] {
            let ctx = Context::default();
            let (names, _) = run(&ctx, &open(Some(&video)), Vec::new());
            assert!(!names.iter().any(|(name, _)| name == choice), "{names:?}");
            run(&ctx, &open(Some(&video)), click(&names, list));
            let (names, _) = run(&ctx, &open(Some(&video)), Vec::new());
            assert_eq!(run(&ctx, &open(Some(&video)), click(&names, choice)).1, [action]);
        }
        // All of it is there without scrolling, down to the last button.
        let ctx = Context::default();
        let (names, _) = run(&ctx, &open(Some(&video)), Vec::new());
        assert_eq!(run(&ctx, &open(Some(&video)), click(&names, "Reset to defaults")).1, [Action::ChangeSettings(Settings::default())]);
        // A video without any has empty lists, and an image has none.
        for (video, wanted) in [(Some(&PlayerState::default()), 2), (None, 0)] {
            let (names, _) = run(&Context::default(), &open(video), Vec::new());
            assert_eq!(names.iter().filter(|(name, _)| name == "None").count(), wanted, "{names:?}");
        }
    }

    #[test]
    fn the_other_controls_are_right_of_the_timeline_or_below_it_when_narrow() {
        // (the widest texts there are)
        let video = PlayerState { duration: 36_000.0, position: 35_999.0, speed: 0.25, ..PlayerState::default() };
        const OTHERS: [&str; 4] = ["Volume", "Slower", "Faster", "Fullscreen"];
        for (width, one_row) in [(480.0, false), (615.0, false), (616.0, true), (800.0, true), (3840.0, true)] {
            let (names, _) = run_in(vec2(width, 600.0), &Context::default(), &model(Some(&video)), Vec::new());
            let place = |name: &str| names.iter().find(|(other, _)| other == name).unwrap_or_else(|| panic!("no {name}: {names:?}")).1;
            let timeline = place("Timeline");
            assert!(timeline.width() >= 120.0, "{width}: the timeline is {} wide", timeline.width());
            for (left, right) in OTHERS.iter().zip(&OTHERS[1..]) {
                let gap = place(right).left() - place(left).right();
                assert!(gap >= 0.0, "{width}: {left} is over {right}");
                assert!(!one_row || gap < 60.0, "{width}: {gap} between {left} and {right}");
            }
            assert!(place("Fullscreen").right() <= width, "{width}: it is cut off");
            let row = ["Back 60 seconds", "Play", "Forward 60 seconds", "Timeline"].map(place);
            assert!(row.windows(2).all(|two| two[0].right() <= two[1].left()), "{width}: {row:?}");
            assert!(place("Volume").contains_rect(place("Mute")), "the wheel works on the speaker too");
            if one_row {
                assert_eq!(place("Mute").center().y, timeline.center().y);
                assert!(place("Mute").left() > timeline.right());
                // Nothing is wasted between the last two.
                assert!(place("Fullscreen").left() - place("Faster").right() < 13.0, "{:?}", (place("Faster"), place("Fullscreen")));
            } else {
                assert!(place("Mute").top() >= timeline.bottom());
            }
        }
    }

    #[test]
    fn the_panel_shows_every_setting_and_changes_it() {
        use crate::settings::{Press, Switch, Turn};
        let ctx = Context::default();
        let (names, _) = run(&ctx, &model(None), Vec::new());
        assert_eq!(run(&ctx, &model(None), click(&names, "Settings")).1, [Action::ToggleSettings]);
        let now = Settings { double_click: Press::Mute, repeat: Switch::On, ..Settings::default() };
        let mouse = ["Click", "Double-click", "Middle-click", "Scroll", if cfg!(target_os = "macos") { "Cmd + scroll" } else { "Ctrl + scroll" }, "Side buttons", "Mute"];
        let general: &[&str] = if cfg!(windows) { &["Startup size", "Fit the file", "Auto-update", "On"] } else { &["Startup size", "Fit the file"] };
        let tabs: [(Category, &[&str]); 4] = [
            (Category::Playback, &["Jump", "5 seconds", "Loop videos", "On"]),
            (Category::Mouse, &mouse),
            (Category::Keys, &["Photos and videos", "Rotate left: Shift + R", "Photos", "Zoom in: Up", "Videos", "Play or pause: Space"]),
            (Category::General, general),
        ];
        for (category, wanted) in tabs {
            let ctx = Context::default();
            let shown = UiModel { settings: panel(category, now), ..model(None) };
            // (tall enough for all the keys)
            let (names, _) = run_in(vec2(800.0, 1000.0), &ctx, &shown, Vec::new());
            for name in wanted {
                assert!(names.iter().any(|(other, _)| other == name), "no {name}: {names:?}");
            }
            for (other, there) in tabs {
                assert!(other == category || !names.iter().any(|(name, _)| name == there[0]), "{category:?} shows {other:?}");
                // Each tab leads to every other one.
                let actions = run_in(vec2(800.0, 1000.0), &ctx, &shown, click(&names, other.label())).1;
                assert_eq!(actions, [Action::ShowCategory(other)]);
            }
        }
        let open = |settings| UiModel { settings: panel(Category::Mouse, settings), ..model(None) };
        // Its list opens, and a choice in it is the new setting.
        let (names, _) = run(&ctx, &open(now), Vec::new());
        run(&ctx, &open(now), click(&names, "Zoom"));
        let (names, _) = run(&ctx, &open(now), Vec::new());
        let changed = Settings { ctrl_scroll: Turn::Jump, ..now };
        assert_eq!(run(&ctx, &open(now), click(&names, "Jump back / forward")).1, [Action::ChangeSettings(changed)]);
        // Resetting the mouse leaves the videos as they were.
        let (names, _) = run(&ctx, &open(now), Vec::new());
        let reset = Settings { double_click: Press::Fullscreen, ..now };
        assert_eq!(run(&ctx, &open(now), click(&names, "Reset to defaults")).1, [Action::ChangeSettings(reset)]);
        assert_eq!(run(&ctx, &open(now), click(&names, "Close settings")).1, [Action::ToggleSettings]);
        let failed = panel(Category::Mouse, now).map(|panel| Panel { error: Some("the disk is full"), ..panel });
        let failed = UiModel { settings: failed, ..model(None) };
        let (names, _) = run(&ctx, &failed, Vec::new());
        assert!(names.iter().any(|(name, _)| name.contains("the disk is full")), "{names:?}");
    }

    #[test]
    fn a_longer_tab_gets_the_room_it_needs() {
        let video = PlayerState::default();
        let ctx = Context::default();
        let size = vec2(800.0, 1000.0);
        let bottom = |category, video| {
            let shown = UiModel { settings: panel(category, Settings::default()), ..model(video) };
            run_in(size, &ctx, &shown, Vec::new());
            let (names, _) = run_in(size, &ctx, &shown, Vec::new());
            names.iter().find(|(name, _)| name == "Reset to defaults").unwrap_or_else(|| panic!("{category:?}: {names:?}")).1.bottom()
        };
        // From short to long and back, and when a video follows a photo while the panel is open.
        let general = bottom(Category::General, None);
        let (mouse, keys) = (bottom(Category::Mouse, None), bottom(Category::Keys, None));
        assert!(general < mouse && mouse < keys && keys < size.y, "{general} {mouse} {keys}");
        assert_eq!(bottom(Category::General, None), general);
        let photo = bottom(Category::Playback, None);
        assert!(bottom(Category::Playback, Some(&video)) > photo + 50.0);
        // In a small window the panel ends above its lower edge, and the rest can be scrolled to.
        let shown = UiModel { settings: panel(Category::Keys, Settings::default()), ..model(None) };
        let small = vec2(480.0, 320.0);
        run_in(small, &ctx, &shown, Vec::new());
        run_in(small, &ctx, &shown, Vec::new());
        let there = |y: &u32| ctx.layer_id_at(pos2(300.0, *y as f32)).is_some_and(|layer| layer.order == Order::Foreground);
        let end = (0..320).rev().find(there);
        assert!(end.is_some_and(|end| (290..=312).contains(&end)), "{end:?}");
    }

    #[test]
    fn a_shortcut_waits_for_its_key() {
        let ctx = Context::default();
        let at = SHORTCUTS.iter().position(|shortcut| shortcut.name == "Rotate left").unwrap();
        let mut settings = Settings::default();
        settings.keys.0[at + 1] = None;
        let open = |catching| UiModel { settings: panel(Category::Keys, settings).map(|panel| Panel { catching, ..panel }), ..model(None) };
        let (names, _) = run(&ctx, &open(None), Vec::new());
        assert!(names.iter().any(|(name, _)| name == "Fullscreen: None"), "{names:?}");
        assert_eq!(run(&ctx, &open(None), click(&names, "Rotate left: Shift + R")).1, [Action::CatchKey(Some(at))]);
        // It says so, and a second click gives up.
        let (names, _) = run(&ctx, &open(Some(at)), Vec::new());
        assert_eq!(run(&ctx, &open(Some(at)), click(&names, "Rotate left: Press a key…")).1, [Action::CatchKey(None)]);
        // The font has what the labels need, and each fits its button beside its name.
        for (shortcut, combo) in SHORTCUTS.iter().zip(settings.keys.0) {
            let label = combo.map_or_else(String::new, Combo::label);
            assert!(ctx.fonts_mut(|fonts| fonts.has_glyphs(&FontId::proportional(14.0), &label)), "{}: {label}", shortcut.name);
        }
        let place = |name: &str| names.iter().find(|(other, _)| other == name).unwrap().1;
        let key = place("Next audio track: A");
        assert!(place("Next audio track").right() <= key.left() && key.right() <= 792.0 - 12.0, "{names:?}");
    }

    #[test]
    fn a_picture_and_a_video_can_be_turned() {
        let video = PlayerState::default();
        for video in [None, Some(&video)] {
            let ctx = Context::default();
            let (names, _) = run(&ctx, &model(video), Vec::new());
            assert_eq!(run(&ctx, &model(video), click(&names, "Rotate right")).1, [Action::Rotate(1)]);
        }
        let (names, _) = run(&Context::default(), &UiModel { turnable: false, ..model(None) }, Vec::new());
        assert!(!names.iter().any(|(name, _)| name == "Rotate right"), "{names:?}");
    }

    #[test]
    fn default_apps_can_be_chosen_only_when_possible() {
        for (can_be_default, wanted) in [(true, vec![Action::ChooseDefaultApps]), (false, vec![])] {
            // In the empty window, though the title bar is hidden, and in the settings.
            let empty = UiModel { name: "", opacity: 0.0, can_be_default, ..model(None) };
            let panel = UiModel { settings: panel(Category::General, Settings::default()), can_be_default, ..model(None) };
            for model in [empty, panel] {
                let ctx = Context::default();
                run(&ctx, &model, Vec::new());
                let (names, _) = run(&ctx, &model, Vec::new());
                let there = names.iter().any(|(name, _)| name == "Choose default apps");
                assert_eq!(there, can_be_default, "{names:?}");
                if there {
                    assert_eq!(run(&ctx, &model, click(&names, "Choose default apps")).1, wanted);
                }
            }
        }
    }

    #[test]
    fn the_version_is_shown_and_a_newer_one_looked_for() {
        fn shows(category: Category, can_check: bool, update: Option<&UpdateNews>, clicked: Option<&str>) -> (Vec<String>, Vec<Action>) {
            let ctx = Context::default();
            let panel = panel(category, Settings::default()).map(|panel| Panel { can_check, update, ..panel });
            let shown = UiModel { settings: panel, ..model(None) };
            run(&ctx, &shown, Vec::new());
            let (names, _) = run(&ctx, &shown, Vec::new());
            let events = clicked.map_or_else(Vec::new, |name| click(&names, name));
            let actions = run(&ctx, &shown, events).1;
            (names.into_iter().map(|(name, _)| name).collect(), actions)
        }
        let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
        let button = "Check for updates".to_owned();
        let (names, actions) = shows(Category::General, true, None, Some(&button));
        assert!(names.contains(&version), "{names:?}");
        assert_eq!(actions, [Action::CheckForUpdates]);
        let names = shows(Category::General, false, None, None).0;
        assert!(names.contains(&version) && !names.contains(&button), "{names:?}");
        let names = shows(Category::Mouse, true, None, None).0;
        assert!(!names.contains(&version) && !names.contains(&button), "{names:?}");
        for (news, text, again) in [
            (UpdateNews::Checking, "Checking…", false),
            (UpdateNews::Newest, "You have the newest version.", true),
            (UpdateNews::Downloading("0.5.0".into()), "Downloading 0.5.0…", false),
            (UpdateNews::Ready("0.5.0".into()), "0.5.0 is ready. It installs after you close RustMedia.", true),
            (UpdateNews::Failed("Could not check: no network".into()), "Could not check: no network", true),
        ] {
            let (names, actions) = shows(Category::General, true, Some(&news), Some(&button));
            assert!(names.iter().any(|name| name == text), "no {text}: {names:?}");
            assert_eq!(actions.len(), usize::from(again), "{news:?}");
        }
        // After it failed, the button works once more, though the mouse has not moved.
        let ctx = Context::default();
        let failed = UpdateNews::Failed("Could not check: no network".into());
        let open = |update| UiModel { settings: panel(Category::General, Settings::default()).map(|panel| Panel { can_check: true, update, ..panel }), ..model(None) };
        run(&ctx, &open(None), Vec::new());
        let (names, _) = run(&ctx, &open(None), Vec::new());
        let press = || click(&names, &button).split_off(1);
        assert_eq!(run(&ctx, &open(None), click(&names, &button)).1, [Action::CheckForUpdates]);
        assert_eq!(run(&ctx, &open(Some(&UpdateNews::Checking)), press()).1, []);
        assert_eq!(run(&ctx, &open(Some(&failed)), press()).1, [Action::CheckForUpdates]);
    }

    #[test]
    fn nothing_but_messages_is_drawn_when_hidden() {
        let ctx = Context::default();
        let hidden = UiModel { opacity: 0.0, error: Some("it is broken"), ..model(None) };
        let (names, _) = run(&ctx, &hidden, Vec::new());
        assert!(!names.iter().any(|(name, _)| name == "Close"), "{names:?}");
    }
}
