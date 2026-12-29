//! Between `egui` and the window: the mouse goes in, and what [`ui::draw`] makes is drawn with [`Gpu`].

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::epaint::{ImageDelta, Primitive};
use egui::{Context, Event, FontData, FontFamily, Modifiers, PointerButton, Pos2, RawInput, Rect, ViewportId, pos2, vec2};

use crate::actions::Action;
use crate::gpu::{ClipRect, Filter, Gpu, GpuError, TextureId, Vertex};
use crate::platform::{self, UpdateNews};
use crate::ui::{self, UiModel};

/// Characters from here on (Chinese, Japanese, Korean and their neighbours) are not in egui's fonts.
const FAR_EAST: char = '\u{2E80}';

/// A font that a thread has read: its file's name and content.
type ReadFont = (String, Vec<u8>);

/// The controls' side of the window.
pub struct Overlay {
    ctx: Context,
    textures: HashMap<egui::TextureId, (TextureId, Filter)>,
    events: Vec<Event>,
    /// Screen pixels in a point.
    scale: f32,
    start: Instant,
    /// Fonts that were asked for, read or not.
    asked: Vec<std::path::PathBuf>,
    fonts: (Sender<ReadFont>, Receiver<ReadFont>),
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Overlay {
    /// `wake` is called, from another thread, when there is something new to draw.
    pub fn new(wake: Arc<dyn Fn() + Send + Sync>) -> Overlay {
        let ctx = Context::default();
        ctx.set_theme(egui::Theme::Dark);
        // Nothing moves by itself: a window that is only looked at takes no work.
        ctx.global_style_mut(|style| style.animation_time = 0.0);
        let start = Instant::now();
        Overlay { ctx, textures: HashMap::new(), events: Vec::new(), scale: 1.0, start, asked: Vec::new(), fonts: channel(), wake }
    }

    /// Follows the screen's scaling.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale;
    }

    /// The mouse is at a place in the window, in pixels.
    pub fn pointer_moved(&mut self, x: f32, y: f32) {
        self.events.push(Event::PointerMoved(self.point(x, y)));
    }

    /// The mouse left the window.
    pub fn pointer_left(&mut self) {
        self.events.push(Event::PointerGone);
    }

    /// The left button went down or up.
    pub fn button(&mut self, x: f32, y: f32, pressed: bool) {
        let pos = self.point(x, y);
        self.events.push(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
    }

    fn point(&self, x: f32, y: f32) -> Pos2 {
        pos2(x / self.scale, y / self.scale)
    }

    /// Whether a control or an open menu is at a place in the window, as last drawn.
    pub fn is_at(&self, x: f32, y: f32) -> bool {
        self.ctx.layer_id_at(self.point(x, y)).is_some_and(|layer| layer.order != egui::Order::Background)
    }

    /// Whether the volume is at a place in the window, as last drawn. The wheel changes it there.
    pub fn is_volume_at(&self, x: f32, y: f32) -> bool {
        ui::volume_place(&self.ctx).is_some_and(|place| place.contains(self.point(x, y)))
    }

    /// Whether a menu is open. It takes every click and the wheel then.
    pub fn menu_open(&self) -> bool {
        egui::Popup::is_any_open(&self.ctx)
    }

    /// The wheel turned by a number of notches.
    pub fn wheel(&mut self, lines: f32) {
        let (unit, delta) = (egui::MouseWheelUnit::Line, vec2(0.0, lines));
        self.events.push(Event::MouseWheel { unit, delta, phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Unknown, modifiers: Modifiers::NONE });
    }

    /// Closes an open menu.
    pub fn close_menus(&self) {
        egui::Popup::close_all(&self.ctx);
    }

    /// Draws the controls into the frame, and returns what was asked for with them, and how soon they want to be drawn again.
    pub fn draw(&mut self, gpu: &mut dyn Gpu, size: (u32, u32), model: &UiModel) -> Result<(Vec<Action>, Duration), GpuError> {
        self.find_fonts(model);
        let (w, h) = (size.0 as f32 / self.scale, size.1 as f32 / self.scale);
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, h))),
            max_texture_side: Some(gpu.max_texture_side() as usize),
            time: Some(self.start.elapsed().as_secs_f64()),
            events: std::mem::take(&mut self.events),
            ..RawInput::default()
        };
        input.viewports.entry(ViewportId::ROOT).or_default().native_pixels_per_point = Some(self.scale);
        let mut actions = Vec::new();
        let mut output = self.ctx.run_ui(input, |ui| actions.extend(ui::draw(ui.ctx(), model)));

        // (taken out at once: egui wants to see that no change was forgotten, also when one fails)
        let set = std::mem::take(&mut output.textures_delta.set);
        let free = std::mem::take(&mut output.textures_delta.free);
        for (id, deltas) in &set {
            for delta in deltas {
                self.set_texture(gpu, *id, delta)?;
            }
        }
        for clipped in self.ctx.tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point) {
            let Primitive::Mesh(mesh) = clipped.primitive else { continue };
            let Some((texture, filter)) = self.textures.get(&mesh.texture_id) else { continue };
            let scale = output.pixels_per_point;
            let vertex = |v: &egui::epaint::Vertex| Vertex {
                pos: [v.pos.x * scale, v.pos.y * scale],
                uv: [v.uv.x, v.uv.y],
                color: v.color.to_array(),
            };
            let vertices: Vec<Vertex> = mesh.vertices.iter().map(vertex).collect();
            let clip = clipped.clip_rect;
            let side = |from: f32, to: f32, most: u32| {
                let from = ((from * scale).round().max(0.0) as u32).min(most);
                (from, ((to * scale).round().max(0.0) as u32).clamp(from, most) - from)
            };
            let ((x, w), (y, h)) = (side(clip.min.x, clip.max.x, size.0), side(clip.min.y, clip.max.y, size.1));
            gpu.draw(*texture, &vertices, &mesh.indices, Some(ClipRect { x, y, w, h }), *filter);
        }
        for id in &free {
            if let Some((texture, _)) = self.textures.remove(id) {
                gpu.destroy_texture(texture);
            }
        }
        let again = output.viewport_output.get(&ViewportId::ROOT).map_or(Duration::MAX, |viewport| viewport.repaint_delay);
        Ok((actions, again))
    }

    fn set_texture(&mut self, gpu: &mut dyn Gpu, id: egui::TextureId, delta: &ImageDelta) -> Result<(), GpuError> {
        let egui::ImageData::Color(image) = &delta.image;
        let rgba: Vec<u8> = image.pixels().iter().flat_map(|color| color.to_array()).collect();
        let [w, h] = image.resolution().map(|side| side as u32);
        if let (Some([x, y]), Some((texture, _))) = (delta.pos, self.textures.get(&id)) {
            return gpu.update_texture(*texture, x as u32, y as u32, w, h, &rgba);
        }
        let filter = if delta.options.magnification == egui::TextureFilter::Nearest { Filter::Nearest } else { Filter::Linear };
        let texture = gpu.create_texture(w, h, &rgba, false)?;
        if let Some((old, _)) = self.textures.insert(id, (texture, filter)) {
            gpu.destroy_texture(old);
        }
        Ok(())
    }

    /// Has the system's own fonts read for names in Chinese, Japanese or Korean: only when there is such a name, because they
    /// take tens of megabytes. Until one is there, the name shows boxes.
    fn find_fonts(&mut self, model: &UiModel) {
        for (name, bytes) in self.fonts.1.try_iter() {
            let families = [FontFamily::Proportional, FontFamily::Monospace];
            let families = families.map(|family| InsertFontFamily { family, priority: FontPriority::Lowest });
            self.ctx.add_font(FontInsert::new(&name, FontData::from_owned(bytes), families.into()));
        }
        let tracks = model.video.into_iter().flat_map(|video| video.audio.iter().chain(&video.subtitles));
        // (Windows says in its own language why something did not work)
        let update = model.settings.and_then(|panel| panel.update).and_then(|news| if let UpdateNews::Failed(why) = news { Some(why.as_str()) } else { None });
        let texts = tracks.map(|track| track.title.as_str()).chain([model.name]).chain(update);
        // (a Japanese name has Chinese characters too, and a font for its syllables draws both as they should be)
        for character in texts.flat_map(str::chars).filter(|character| *character >= FAR_EAST) {
            let Some(path) = platform::font_for(character).filter(|path| !self.asked.contains(path)) else { continue };
            self.asked.push(path.clone());
            let (sender, wake) = (self.fonts.0.clone(), self.wake.clone());
            std::thread::spawn(move || {
                if let Ok(bytes) = std::fs::read(&path) {
                    let _ = sender.send((path.to_string_lossy().into_owned(), bytes));
                    wake();
                }
            });
        }
    }
}
