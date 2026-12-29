//! Where a picture is in the window: fitting, zooming, panning and turning.

/// The largest zoom: one picture pixel as 32 screen pixels.
const MAX_SCALE: f32 = 32.0;
/// What one step of zooming multiplies the scale by.
const STEP: f32 = 1.2;

/// The steps that a pinch of two fingers stands for, which makes the picture larger by this part of it, or smaller when negative.
pub fn steps_for(growth: f32) -> f32 {
    (1.0 + growth).max(0.1).ln() / STEP.ln()
}
/// The smallest window a file opens in, in points: the controls have to fit.
const SMALLEST_WINDOW: (u32, u32) = (480, 320);

/// The size of `image` made to fit in `room`, never larger than it is.
pub fn fit_size(image: (u32, u32), room: (u32, u32)) -> (u32, u32) {
    let scale = fit_scale(image, room);
    let side = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (side(image.0), side(image.1))
}

/// Whether two sizes are the same up to rounding.
pub fn close_to(a: (u32, u32), b: (u32, u32)) -> bool {
    a.0.abs_diff(b.0) <= 1 && a.1.abs_diff(b.1) <= 1
}

/// How much `image` has to shrink to fit in `room`, at most 1.
fn fit_scale(image: (u32, u32), room: (u32, u32)) -> f64 {
    let ratio = |image: u32, room: u32| f64::from(room.max(1)) / f64::from(image.max(1));
    ratio(image.0, room.0).min(ratio(image.1, room.1)).min(1.0)
}

/// The most that the first window takes of the screen: 80%.
pub fn part_of_screen(screen: (u32, u32)) -> (u32, u32) {
    (screen.0 * 4 / 5, screen.1 * 4 / 5)
}

/// The size of the window for its first file: the file's own, as far as [`part_of_screen`] allows. `scale`: screen pixels in
/// a point.
pub fn initial_window_size(media: (u32, u32), screen: (u32, u32), scale: f64) -> (u32, u32) {
    let (w, h) = fit_size(media, part_of_screen(screen));
    let least = |points: u32, screen: u32| ((f64::from(points) * scale).round() as u32).min(screen);
    (w.max(least(SMALLEST_WINDOW.0, screen.0)), h.max(least(SMALLEST_WINDOW.1, screen.1)))
}

/// The size of a window that was `points` large when it was closed, on a screen that may be another one now.
pub fn remembered_window_size(points: (u32, u32), screen: (u32, u32), scale: f64) -> (u32, u32) {
    let side = |points: u32, least: u32, screen: u32| {
        let pixels = |points: u32| (f64::from(points) * scale).round() as u32;
        pixels(points.max(least)).min(screen)
    };
    (side(points.0, SMALLEST_WINDOW.0, screen.0), side(points.1, SMALLEST_WINDOW.1, screen.1))
}

/// A part of the desktop: a screen, or what the taskbar leaves of it. In pixels, or in what [`Area::in_units`] made of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub corner: (i32, i32),
    pub size: (u32, u32),
}

impl Area {
    /// The same area counted in units of so many pixels.
    pub fn in_units(self, pixels: f64) -> Area {
        let (at, side) = (|at: i32| (f64::from(at) / pixels).round() as i32, |side: u32| (f64::from(side) / pixels).round() as u32);
        Area { corner: (at(self.corner.0), at(self.corner.1)), size: (side(self.size.0), side(self.size.1)) }
    }

    pub fn middle(&self) -> (i32, i32) {
        (self.corner.0 + (self.size.0 / 2) as i32, self.corner.1 + (self.size.1 / 2) as i32)
    }

    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        let within = |at: i32, start: i32, length: u32| at >= start && at.abs_diff(start) < length;
        within(x, self.corner.0, self.size.0) && within(y, self.corner.1, self.size.1)
    }

    /// The corner of a window that has its middle here, or as near as it can be with the whole window in the area. A larger one
    /// starts at the area's corner: the title bar is at the top.
    pub fn place(&self, window: (u32, u32), middle: (i32, i32)) -> (i32, i32) {
        let along = |middle: i32, size: u32, start: i32, length: u32| {
            (middle - (size / 2) as i32).min(start + length.saturating_sub(size) as i32).max(start)
        };
        (
            along(middle.0, window.0, self.corner.0, self.size.0),
            along(middle.1, window.1, self.corner.1, self.size.1),
        )
    }
}

/// A picture's place in a window, in screen pixels.
#[derive(Clone, Debug)]
pub struct View {
    image: (u32, u32),
    window: (u32, u32),
    /// Fitted, it fills the window even if it is smaller. mpv does that with a video.
    fills: bool,
    /// Clockwise quarter turns, 0 to 3.
    turns: i32,
    /// `None` while the picture is fitted, so it stays fitted when the window changes.
    zoomed: Option<f32>,
    /// From the window's middle to the picture's.
    offset: (f32, f32),
}

impl View {
    /// A picture fitted into a window.
    pub fn new(image: (u32, u32), window: (u32, u32)) -> View {
        View { image, window, fills: false, turns: 0, zoomed: None, offset: (0.0, 0.0) }
    }

    /// The same for a video, which is enlarged to fill the window.
    pub fn filling(image: (u32, u32), window: (u32, u32)) -> View {
        View { fills: true, ..View::new(image, window) }
    }

    /// The picture's size as it is turned now.
    fn turned(&self) -> (u32, u32) {
        if self.turns % 2 == 0 { self.image } else { (self.image.1, self.image.0) }
    }

    /// The scale at which the whole picture is seen.
    fn fitted(&self) -> f32 {
        let (image, window) = (self.turned(), self.window);
        if !self.fills {
            return fit_scale(image, window) as f32;
        }
        let ratio = |image: u32, window: u32| window.max(1) as f32 / image.max(1) as f32;
        ratio(image.0, window.0).min(ratio(image.1, window.1))
    }

    /// Whether the whole picture is fitted into the window.
    pub fn is_fit(&self) -> bool {
        self.zoomed.is_none()
    }

    /// Screen pixels for one picture pixel.
    pub fn scale(&self) -> f32 {
        self.zoomed.unwrap_or_else(|| self.fitted())
    }

    /// The box the unturned picture is fitted into, to decode it at just that size.
    pub fn room(&self) -> (u32, u32) {
        if self.turns % 2 == 0 { self.window } else { (self.window.1, self.window.0) }
    }

    /// Follows the window's size.
    pub fn set_window(&mut self, window: (u32, u32)) {
        self.window = window;
        self.settle(self.zoomed);
    }

    /// Zooms by a number of steps, out when negative. The picture's point at `at` stays where it is.
    pub fn zoom(&mut self, steps: f32, at: (f32, f32)) {
        self.scale_to(self.scale() * STEP.powf(steps), at);
    }

    /// Between the whole picture and one picture pixel for one screen pixel. The point at `at` stays where it is.
    pub fn toggle_fit(&mut self, at: (f32, f32)) {
        if self.is_fit() { self.scale_to(1.0, at) } else { self.fit() }
    }

    fn scale_to(&mut self, scale: f32, at: (f32, f32)) {
        let (old, fitted) = (self.scale(), self.fitted());
        let new = scale.clamp(fitted, MAX_SCALE.max(fitted));
        // The distance from `at` to the picture's middle grows as the picture does.
        let keep = |at: f32, window: u32, offset: f32| {
            let at = at - window as f32 / 2.0;
            at - (at - offset) * (new / old)
        };
        self.offset = (keep(at.0, self.window.0, self.offset.0), keep(at.1, self.window.1, self.offset.1));
        self.settle(Some(new));
    }

    /// The place in mpv's terms: the enlargement from fitted, as a power of two, and how far the picture's middle is from the
    /// window's, as a part of the picture's size.
    pub fn for_mpv(&self) -> (f32, f32, f32) {
        let ((w, h), scale) = (self.turned(), self.scale());
        ((scale / self.fitted()).log2(), self.offset.0 / (w.max(1) as f32 * scale), self.offset.1 / (h.max(1) as f32 * scale))
    }

    /// Shows the whole picture.
    pub fn fit(&mut self) {
        self.settle(None);
    }

    /// Shows one picture pixel as one screen pixel, from the picture's middle.
    pub fn actual_size(&mut self) {
        self.offset = (0.0, 0.0);
        self.settle(Some(1.0));
    }

    /// Moves the picture by a distance on the screen, as far as it reaches beyond the window.
    pub fn pan(&mut self, dx: f32, dy: f32) {
        self.offset = (self.offset.0 + dx, self.offset.1 + dy);
        self.settle(self.zoomed);
    }

    /// How far it is turned: clockwise quarter turns, 0 to 3.
    pub fn turns(&self) -> i32 {
        self.turns
    }

    /// Turns the picture clockwise by quarter turns, around the window's middle.
    pub fn rotate(&mut self, quarter_turns: i32) {
        for _ in 0..quarter_turns.rem_euclid(4) {
            self.turns = (self.turns + 1) % 4;
            self.offset = (-self.offset.1, self.offset.0);
        }
        self.settle(self.zoomed);
    }

    /// Takes a scale, and brings the picture back to where it may be: centred on an axis it does not fill, with no gap at an
    /// edge on one it does.
    fn settle(&mut self, scale: Option<f32>) {
        let fitted = self.fitted();
        // (a hair above fitted is fitted: rounding must not leave a view that looks fitted and does not follow the window)
        self.zoomed = scale.filter(|scale| *scale > fitted * 1.0001);
        let (scale, turned) = (self.scale(), self.turned());
        let hold = |offset: f32, image: u32, window: u32| {
            let beyond = ((image as f32 * scale - window as f32) / 2.0).max(0.0);
            offset.clamp(-beyond, beyond)
        };
        self.offset = (hold(self.offset.0, turned.0, self.window.0), hold(self.offset.1, turned.1, self.window.1));
    }

    /// Whether pixels of this size, unturned, are what the fitted picture needs. One more or less is rounding.
    pub fn suits(&self, pixels: (u32, u32)) -> bool {
        self.is_fit() && close_to(pixels, fit_size(self.image, self.room()))
    }

    /// Where the picture's own top left, top right, bottom right and bottom left corners are in the window. Pixels that
    /// [suit](View::suits) get just their own size, so that each falls on one of the screen's.
    pub fn corners(&self, pixels: (u32, u32)) -> [[f32; 2]; 4] {
        let (turned, scale) = (self.turned(), self.scale());
        let (w, h) = if self.suits(pixels) {
            let (w, h) = if self.turns % 2 == 0 { pixels } else { (pixels.1, pixels.0) };
            (w as f32, h as f32)
        } else {
            (turned.0 as f32 * scale, turned.1 as f32 * scale)
        };
        let mut x = (self.window.0 as f32 - w) / 2.0 + self.offset.0;
        let mut y = (self.window.1 as f32 - h) / 2.0 + self.offset.1;
        if self.is_fit() || scale == 1.0 {
            // Picture pixels and screen pixels match one to one: half a pixel off would blur every one of them.
            (x, y) = (x.floor(), y.floor());
        }
        let mut corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        // After one clockwise turn the picture's top left corner is at the top right.
        corners.rotate_left(self.turns as usize);
        corners
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pinch_makes_the_picture_as_much_larger_as_it_says() {
        assert!((STEP.powf(steps_for(0.5)) - 1.5).abs() < 1e-4);
        assert!((STEP.powf(steps_for(-0.25)) - 0.75).abs() < 1e-4);
        assert_eq!(steps_for(0.0), 0.0);
        assert!(steps_for(-3.0).is_finite());
    }

    /// The picture point, 0 to 1 each way, at a place in the window. For unturned pictures.
    fn point_at(view: &View, at: (f32, f32)) -> (f32, f32) {
        let [a, _, c, _] = view.corners((0, 0));
        ((at.0 - a[0]) / (c[0] - a[0]), (at.1 - a[1]) / (c[1] - a[1]))
    }

    fn size(view: &View) -> (f32, f32) {
        let corners = view.corners((0, 0));
        let span = |axis: usize| {
            let values = corners.map(|corner| corner[axis]);
            values.iter().copied().fold(f32::MIN, f32::max) - values.iter().copied().fold(f32::MAX, f32::min)
        };
        (span(0), span(1))
    }

    #[test]
    fn the_first_window_has_the_files_size_within_the_screen() {
        assert_eq!(initial_window_size((1000, 500), (1920, 1080), 1.0), (1000, 500));
        assert_eq!(initial_window_size((6000, 4000), (1920, 1080), 1.0), (1296, 864));
        assert_eq!(initial_window_size((16, 16), (1920, 1080), 1.0), (480, 320));
        // (at 200% the controls are twice as large, in pixels)
        assert_eq!(initial_window_size((16, 16), (3840, 2160), 2.0), (960, 640));
        assert_eq!(initial_window_size((16, 16), (800, 600), 2.0), (800, 600));
    }

    #[test]
    fn a_picture_fits_and_is_never_enlarged_for_it() {
        let view = View::new((4000, 2000), (1000, 1000));
        assert_eq!(view.scale(), 0.25);
        assert_eq!(view.corners((0, 0)), [[0.0, 250.0], [1000.0, 250.0], [1000.0, 750.0], [0.0, 750.0]]);
        assert_eq!(View::new((100, 100), (1000, 1000)).scale(), 1.0);
    }

    #[test]
    fn the_point_under_the_mouse_stays() {
        let mut view = View::new((4000, 4000), (1000, 1000));
        view.zoom(5.0, (300.0, 600.0));
        for steps in [3.0, -2.0, 0.5] {
            let at = (420.0, 310.0);
            let before = point_at(&view, at);
            view.zoom(steps, at);
            let after = point_at(&view, at);
            let pixels = 4000.0 * view.scale();
            let moved = ((after.0 - before.0) * pixels, (after.1 - before.1) * pixels);
            assert!(moved.0.abs() < 0.01 && moved.1.abs() < 0.01, "{moved:?}");
        }
    }

    #[test]
    fn zoom_has_limits() {
        let mut view = View::new((4000, 2000), (1000, 1000));
        view.zoom(-50.0, (0.0, 0.0));
        assert_eq!(view.scale(), 0.25);
        assert!(view.is_fit());
        view.zoom(500.0, (0.0, 0.0));
        assert_eq!(view.scale(), 32.0);
    }

    #[test]
    fn a_remembered_window_fits_the_screen_it_opens_on() {
        assert_eq!(remembered_window_size((960, 600), (3840, 2160), 1.0), (960, 600));
        assert_eq!(remembered_window_size((960, 600), (3840, 2160), 1.5), (1440, 900));
        assert_eq!(remembered_window_size((3000, 2000), (1920, 1080), 1.0), (1920, 1080));
        assert_eq!(remembered_window_size((10, 10), (1920, 1080), 1.0), (480, 320));
    }

    #[test]
    fn screens_of_different_scaling_do_not_overlap_in_points() {
        // What winit says about a Retina screen, and about an ordinary one right of it.
        let (retina, beside) = (Area { corner: (0, 0), size: (3024, 1964) }, Area { corner: (1512, 0), size: (1920, 1080) });
        let window = Area { corner: (2172, 340), size: (600, 400) };
        assert!(retina.contains(window.middle()) && beside.contains(window.middle()));
        let (retina, beside, window) = (retina.in_units(2.0), beside.in_units(1.0), window.in_units(1.0));
        assert!(!retina.contains(window.middle()) && beside.contains(window.middle()));
        assert_eq!((retina.size, Area { corner: (-1921, 7), size: (3, 5) }.in_units(1.0)), ((1512, 982), Area { corner: (-1921, 7), size: (3, 5) }));
    }

    #[test]
    fn a_window_opens_around_the_last_place_and_stays_on_the_screen() {
        // A screen left of the main one, and lower.
        let left = Area { corner: (-3440, 378), size: (3440, 1440) };
        assert_eq!(left.middle(), (-1720, 1098));
        assert!(left.contains((-3440, 378)) && left.contains((-1, 1817)));
        assert!(!left.contains((0, 1000)) && !left.contains((-1720, 377)) && !left.contains((-3441, 1000)));
        assert_eq!(left.place((1000, 600), (-2000, 1000)), (-2500, 700));
        // Whatever the file's size, the middle is the same, until an edge is in the way.
        let window = Area { corner: left.place((1001, 601), (-2000, 1000)), size: (1001, 601) };
        assert_eq!(window.middle(), (-2000, 1000));
        assert_eq!(left.place((1000, 600), (-3400, 400)), (-3440, 378));
        assert_eq!(left.place((1000, 600), (-10, 1800)), (-1000, 1218));
        assert_eq!(left.place((4000, 2000), (-10, 1800)), left.corner);
    }

    #[test]
    fn a_video_fills_the_window_and_zooms_from_there() {
        let mut view = View::filling((320, 180), (1280, 720));
        assert_eq!((view.scale(), view.for_mpv()), (4.0, (0.0, 0.0, 0.0)));
        view.zoom(-3.0, (0.0, 0.0));
        assert!(view.is_fit(), "it never gets smaller than the window");
        view.zoom(2.0, (0.0, 0.0));
        let (zoom, x, y) = view.for_mpv();
        assert!((zoom - 1.44f32.log2()).abs() < 1e-4);
        // The window's corner is still the video's: half of what does not fit is on each side.
        let part = (1.44 - 1.0) / 2.0 / 1.44;
        assert!((x - part).abs() < 1e-4 && (y - part).abs() < 1e-4, "{x} {y}");
        // Tiny videos are enlarged more than anything can be zoomed.
        let mut tiny = View::filling((16, 16), (3840, 2160));
        tiny.zoom(1.0, (0.0, 0.0));
        assert!(tiny.is_fit());
    }

    #[test]
    fn fit_and_actual_size_take_turns() {
        let mut view = View::new((4000, 2000), (1000, 1000));
        view.toggle_fit((500.0, 500.0));
        assert_eq!(view.scale(), 1.0);
        view.toggle_fit((500.0, 500.0));
        assert!(view.is_fit());
    }

    #[test]
    fn no_gap_opens_at_an_edge() {
        let mut view = View::new((4000, 1000), (1000, 1000));
        view.zoom(4.0, (500.0, 500.0)); // about 0.52: wider than the window, but not as high
        view.pan(1e6, 1e6);
        let [a, _, c, _] = view.corners((0, 0));
        assert_eq!(a[0], 0.0);
        assert!((a[1] - (1000.0 - c[1])).abs() < 0.01, "not centred: {a:?} {c:?}");
        view.pan(-1e6, 0.0);
        assert!((view.corners((0, 0))[2][0] - 1000.0).abs() < 0.01);
    }

    #[test]
    fn turning_swaps_the_sides_and_four_turns_are_none() {
        let mut view = View::new((400, 200), (300, 300));
        let start = view.corners((0, 0));
        view.rotate(1);
        assert_eq!(size(&view), (150.0, 300.0));
        assert_eq!(view.room(), (300, 300));
        // the picture's top left corner is now at the top right
        assert_eq!(view.corners((0, 0))[0], [225.0, 0.0]);
        view.rotate(-1);
        assert_eq!(view.corners((0, 0)), start);
        view.zoom(4.0, (10.0, 20.0));
        let zoomed = view.corners((0, 0));
        view.rotate(4);
        assert_eq!(view.corners((0, 0)), zoomed);
    }

    #[test]
    fn pixels_made_for_the_window_keep_their_size() {
        let mut view = View::new((3000, 2000), (1000, 1000));
        assert!(view.suits((1000, 667)) && view.suits((1000, 666)) && !view.suits((3000, 2000)));
        assert_eq!(view.corners((1000, 666)), [[0.0, 167.0], [1000.0, 167.0], [1000.0, 833.0], [0.0, 833.0]]);
        view.rotate(1);
        assert_eq!(view.corners((1000, 666))[0], [833.0, 0.0]);
        view.actual_size();
        assert!(!view.suits((1000, 667)));
    }

    #[test]
    fn a_fitted_picture_follows_the_window_and_a_zoomed_one_keeps_its_scale() {
        let mut view = View::new((4000, 2000), (1000, 1000));
        view.set_window((2000, 2000));
        assert_eq!(view.scale(), 0.5);
        view.actual_size();
        view.set_window((1000, 1000));
        assert_eq!(view.scale(), 1.0);
        view.set_window((5000, 5000));
        assert!(view.is_fit());
    }
}
