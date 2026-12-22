use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Once},
    time::Duration,
};

use i_slint_backend_testing::{
    AccessibleRole, ElementHandle, TestingBackend, TestingBackendOptions, mock_elapsed_time,
};
use i_slint_core::{
    InternalToken,
    input::{TouchHistory, TouchPhase},
    lengths::{LogicalEdges, logical_point_from_api},
    platform::InternalEvent,
    window::WindowInner,
};
use image::{Rgba, RgbaImage};
use sillon_presentation::{Intent, ShellView, ViewUpdate};
use sillon_ui::{Dispatch, Ui};
use slint::{LogicalPosition, LogicalSize, platform::WindowEvent};

use crate::content;

/// A common phone, in points.
const SIZE: LogicalSize = LogicalSize::new(390.0, 844.0);
const FRAME: Duration = Duration::from_millis(16);

/// Differences no eye can see: rounding varies with the processor.
const INVISIBLE: u8 = 10;
/// Share of the pixels that may differ more than that.
const ALLOWED: f64 = 0.000_1;

/// The app's window in front of nobody. What the user does piles up in `intents`.
pub struct Stage {
    ui: Ui,
    artwork: Arc<content::Covers>,
    intents: Rc<RefCell<Vec<Intent>>>,
}

impl Stage {
    pub fn open() -> Self {
        static PLATFORM: Once = Once::new();
        PLATFORM.call_once(|| {
            slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
                mock_time: true,
                threading: true,
                renderer_name: Some("skia".into()),
            })))
            .expect("the first platform of the process");
        });
        let intents: Rc<RefCell<Vec<Intent>>> = Rc::default();
        let heard = intents.clone();
        let dispatch: Dispatch = Rc::new(move |intent| heard.borrow_mut().push(intent));
        let artwork = Arc::new(content::Covers::default());
        let ui = Ui::new(&dispatch, artwork.clone(), "en").expect("a window");
        let window = slint::ComponentHandle::window(ui.window());
        window.set_size(SIZE);
        slint::ComponentHandle::show(ui.window()).expect("a window");
        let stage = Self { ui, artwork, intents };
        stage.draw(ViewUpdate::Shell(ShellView { signed_in: true, ..ShellView::default() }));
        stage
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    pub fn artwork(&self) -> &content::Covers {
        &self.artwork
    }

    /// Gives the window another shape, as a tablet or two apps side by side do, with the system bars
    /// and the camera on its edges.
    pub fn resize(&self, width: f32, height: f32, covered: LogicalEdges) {
        let window = slint::ComponentHandle::window(self.ui.window());
        window.set_size(LogicalSize::new(width, height));
        WindowInner::from_pub(window).set_window_item_safe_area(covered);
    }

    /// Opens a keyboard at the bottom of the screen, as Android reports it.
    pub fn open_keyboard(&self, height: f32) {
        let window = slint::ComponentHandle::window(self.ui.window());
        let size = window.size().to_logical(window.scale_factor());
        window.set_virtual_keyboard(
            LogicalPosition::new(0.0, size.height - height),
            LogicalSize::new(size.width, height),
            InternalToken,
        );
    }

    pub fn draw(&self, update: ViewUpdate) {
        self.ui.draw(update);
    }

    /// Lets animations play, one frame after the other, then images arrive.
    #[allow(clippy::unused_self, reason = "the clock is shared, but only a stage makes it move")]
    pub fn wait(&self, time: Duration) {
        let mut left = time;
        while !left.is_zero() {
            let step = left.min(FRAME);
            mock_elapsed_time(step);
            left -= step;
        }
        Self::receive_images();
    }

    /// A long time during which nothing moves on screen, in one step.
    #[allow(clippy::unused_self, reason = "as for `wait`")]
    pub fn let_pass(&self, time: Duration) {
        mock_elapsed_time(time);
        Self::receive_images();
    }

    /// Everything has settled.
    pub fn settle(&self) {
        self.picture();
        self.wait(Duration::from_secs(1));
        self.picture();
        self.wait(Duration::from_secs(1));
    }

    fn receive_images() {
        slint::invoke_from_event_loop(|| slint::quit_event_loop().expect("a running loop"))
            .expect("an event loop");
        slint::run_event_loop_until_quit().expect("an event loop");
    }

    /// What was asked since the last call.
    pub fn intents(&self) -> Vec<Intent> {
        self.intents.take()
    }

    // --- Touch -----------------------------------------------------------------------------------

    pub fn element(&self, label: &str) -> ElementHandle {
        let mut found = ElementHandle::find_by_accessible_label(self.ui.window(), label);
        found.next().unwrap_or_else(|| panic!("nothing is called {label:?}"))
    }

    pub fn shows(&self, label: &str) -> bool {
        ElementHandle::find_by_accessible_label(self.ui.window(), label).next().is_some()
    }

    pub fn center_of(&self, label: &str) -> LogicalPosition {
        center(&self.element(label))
    }

    /// Top and bottom of an element.
    pub fn extent_of(&self, label: &str) -> (f32, f32) {
        let element = self.element(label);
        let top = element.absolute_position().y;
        (top, top + element.size().height)
    }

    /// Where to tap to write in a field. Its title often has the same name.
    pub fn field(&self, label: &str) -> LogicalPosition {
        let mut found = ElementHandle::find_by_accessible_label(self.ui.window(), label)
            .filter(|element| element.accessible_role() == Some(AccessibleRole::TextInput));
        center(&found.next().unwrap_or_else(|| panic!("no field is called {label:?}")))
    }

    pub fn tap(&self, label: &str) {
        self.tap_at(self.center_of(label));
    }

    pub fn tap_at(&self, position: LogicalPosition) {
        self.press(position);
        self.wait(Duration::from_millis(50));
        self.release(position);
        self.wait(Duration::from_millis(50));
    }

    /// The finger stays down for `time` without moving.
    pub fn hold(&self, position: LogicalPosition, time: Duration) {
        self.press(position);
        self.wait(time);
        self.release(position);
        self.wait(Duration::from_millis(50));
    }

    /// The finger goes straight from one point to the other in `time`, without leaving the screen.
    pub fn slide(&self, from: LogicalPosition, to: LogicalPosition, time: Duration) {
        self.press(from);
        self.move_from(from, to, time);
    }

    /// The finger stays where it is for `rest`, then goes away.
    pub fn rest_then_slide(&self, from: LogicalPosition, to: LogicalPosition, rest: Duration) {
        self.press(from);
        self.wait(rest);
        self.move_from(from, to, Duration::from_millis(300));
        self.release(to);
    }

    fn move_from(&self, from: LogicalPosition, to: LogicalPosition, time: Duration) {
        let steps = u16::try_from((time.as_millis() / FRAME.as_millis()).max(1)).unwrap();
        for step in 1..=steps {
            let part = f32::from(step) / f32::from(steps);
            self.drag_to(LogicalPosition::new(
                from.x + (to.x - from.x) * part,
                from.y + (to.y - from.y) * part,
            ));
        }
    }

    /// One more frame, with the finger elsewhere.
    pub fn drag_to(&self, position: LogicalPosition) {
        self.wait(FRAME);
        self.touch(position, TouchPhase::Moved);
    }

    pub fn swipe(&self, from: LogicalPosition, to: LogicalPosition, time: Duration) {
        self.slide(from, to, time);
        self.release(to);
        self.wait(Duration::from_millis(50));
    }

    /// A mouse or a pen goes over the screen without touching it, then away.
    pub fn hover(&self, from: LogicalPosition, to: LogicalPosition) {
        for position in [from, to] {
            self.event(WindowEvent::PointerMoved { position });
            self.wait(FRAME);
        }
        self.event(WindowEvent::PointerExited);
        self.wait(FRAME);
    }

    fn press(&self, position: LogicalPosition) {
        self.touch(position, TouchPhase::Started);
    }

    pub fn release(&self, position: LogicalPosition) {
        self.touch(position, TouchPhase::Ended);
    }

    /// As Android sends them: Slint does not treat a finger like a mouse.
    fn touch(&self, position: LogicalPosition, phase: TouchPhase) {
        self.event(WindowEvent::internal(InternalEvent::Touch {
            id: 0,
            position: logical_point_from_api(position),
            phase,
            event_time: None,
            history: TouchHistory::default(),
        }));
    }

    pub fn write(&self, text: &str) {
        for letter in text.chars() {
            let text: slint::SharedString = letter.into();
            self.event(WindowEvent::KeyPressed { text: text.clone() });
            self.event(WindowEvent::KeyReleased { text });
        }
        self.wait(FRAME);
    }

    fn event(&self, event: WindowEvent) {
        slint::ComponentHandle::window(self.ui.window()).dispatch_event(event);
    }

    // --- Pictures --------------------------------------------------------------------------------

    pub fn picture(&self) -> RgbaImage {
        let window = slint::ComponentHandle::window(self.ui.window());
        let picture = window.take_snapshot().expect("a picture");
        RgbaImage::from_raw(picture.width(), picture.height(), picture.as_bytes().to_vec())
            .expect("four bytes per pixel")
    }

    /// Compares the screen with `tests/looks/<name>.png`.
    ///
    /// `UPDATE_LOOKS=1 cargo test -p sillon-ui --test window` accepts the screens as they are: look
    /// at the images before committing them. After a failure, what was seen and the differences are
    /// in `tmp/looks`.
    pub fn compare(&self, name: &str) {
        let seen = self.picture();
        let reference = looks().join(format!("{name}.png"));
        if std::env::var_os("UPDATE_LOOKS").is_some() {
            fs::create_dir_all(looks()).unwrap();
            seen.save(&reference).unwrap();
            return;
        }
        let expected = image::open(&reference)
            .unwrap_or_else(|error| panic!("no reference for {name}: {error}"))
            .into_rgba8();
        assert_eq!(expected.dimensions(), seen.dimensions(), "{name} changed size");
        let (share, differences) = differences(&expected, &seen);
        if share > ALLOWED {
            let failures = failures();
            fs::create_dir_all(&failures).unwrap();
            seen.save(failures.join(format!("{name}.png"))).unwrap();
            differences.save(failures.join(format!("{name}-differences.png"))).unwrap();
            panic!(
                "{name}: {:.2} % of the screen changed, see {}",
                share * 100.0,
                failures.display()
            );
        }
    }
}

fn center(element: &ElementHandle) -> LogicalPosition {
    let (at, size) = (element.absolute_position(), element.size());
    LogicalPosition::new(at.x + size.width / 2.0, at.y + size.height / 2.0)
}

fn looks() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/looks")
}

fn failures() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("looks")
}

/// Share of the pixels that visibly differ, and an image of where they are.
fn differences(expected: &RgbaImage, seen: &RgbaImage) -> (f64, RgbaImage) {
    let mut count = 0_u32;
    let marked = RgbaImage::from_fn(expected.width(), expected.height(), |x, y| {
        let (before, after) = (expected.get_pixel(x, y), seen.get_pixel(x, y));
        let farthest = before.0.iter().zip(after.0).map(|(a, b)| a.abs_diff(b)).max();
        if farthest.is_some_and(|difference| difference > INVISIBLE) {
            count += 1;
            Rgba([255, 0, 80, 255])
        } else {
            let [red, green, blue, _] = before.0;
            Rgba([red / 4, green / 4, blue / 4, 255])
        }
    });
    let all = expected.width() * expected.height();
    (f64::from(count) / f64::from(all), marked)
}
