//! The Slint interface.
//!
//! [`Ui`] owns the window. It draws the [`ViewUpdate`](sillon_presentation::ViewUpdate)s it
//! receives and turns gestures into [`Intent`](sillon_presentation::Intent)s. It takes no
//! decision: anything worth a test without a window belongs to `sillon-presentation`.

mod actions;
mod convert;
mod covers;
mod language;
mod render;
mod tint;

// The generated code follows its own style.
#[allow(clippy::all, clippy::pedantic, clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[allow(clippy::todo, missing_debug_implementations, unreachable_pub)]
mod generated {
    slint::include_modules!();
}

use std::{rc::Rc, sync::Arc};

use sillon_application::ports::ArtworkSource;
use sillon_presentation::{Intent, View, ViewUpdate};
use slint::ComponentHandle;

pub use generated::AppWindow;

/// Receives what the user does. Called on the UI thread: must return at once.
pub type Dispatch = Rc<dyn Fn(Intent)>;

/// The window and what keeps it alive. Lives on the UI thread.
#[expect(missing_debug_implementations, reason = "the generated window has none")]
pub struct Ui {
    window: AppWindow,
}

impl Ui {
    /// Creates the window on the platform already chosen with `slint::platform::set_platform`.
    /// `system_language` is a BCP 47 tag such as `fr-CA`.
    pub fn new(
        dispatch: &Dispatch,
        artwork: Arc<dyn ArtworkSource>,
        system_language: &str,
    ) -> Result<Self, slint::PlatformError> {
        let window = AppWindow::new()?;
        language::follow_system(system_language);
        covers::install(&window, artwork);
        actions::connect(&window, dispatch);
        Ok(Self { window })
    }

    pub fn window(&self) -> &AppWindow {
        &self.window
    }

    /// Follows the system setting of people who asked for no animation.
    pub fn reduce_motion(&self, reduced: bool) {
        self.window.global::<generated::Theme<'_>>().set_reduced_motion(reduced);
    }

    /// Draws one update. On the UI thread.
    pub fn draw(&self, update: ViewUpdate) {
        render::apply(&self.window, update);
    }

    /// A handle that can be given to the core: it may be called from any thread.
    pub fn view<F: Fn() + Send + Sync + 'static>(&self, leave: F) -> impl View + use<F> {
        RemoteView { window: self.window.as_weak(), leave: Box::new(leave) }
    }

    /// Shows the window and handles events until the app quits.
    pub fn run(&self) -> Result<(), slint::PlatformError> {
        self.window.run()
    }
}

struct RemoteView {
    window: slint::Weak<AppWindow>,
    leave: Box<dyn Fn() + Send + Sync>,
}

impl View for RemoteView {
    fn update(&self, update: ViewUpdate) {
        if update == ViewUpdate::LeaveApp {
            (self.leave)();
            return;
        }
        // An error means that the event loop has ended: nobody is watching.
        let _ = self.window.upgrade_in_event_loop(move |window| render::apply(&window, update));
    }
}
