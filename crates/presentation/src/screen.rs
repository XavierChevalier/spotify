use std::{fmt, sync::Arc};

use crate::{View, ViewUpdate};

/// Parts of the screen that are drawn on their own, in the order they are sent: what a page or a
/// sheet shows leaves before what opens it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Onboarding,
    Home,
    Search,
    Library,
    Page,
    Player,
    Queue,
    Lyrics,
    Devices,
    Settings,
    Sheet,
    Notice,
    Shell,
}

impl Region {
    const ALL: [Self; 13] = [
        Self::Onboarding,
        Self::Home,
        Self::Search,
        Self::Library,
        Self::Page,
        Self::Player,
        Self::Queue,
        Self::Lyrics,
        Self::Devices,
        Self::Settings,
        Self::Sheet,
        Self::Notice,
        Self::Shell,
    ];
}

/// Knows what is on screen, so that only changes are sent.
pub struct Screen {
    view: Arc<dyn View>,
    stale: [bool; Region::ALL.len()],
    shown: Vec<ViewUpdate>,
}

impl fmt::Debug for Screen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Screen").field("stale", &self.stale).finish_non_exhaustive()
    }
}

impl Screen {
    pub fn new(view: Arc<dyn View>) -> Self {
        Self { view, stale: [true; Region::ALL.len()], shown: Vec::new() }
    }

    /// Something shown there may have changed.
    pub fn touch(&mut self, region: Region) {
        self.stale[region as usize] = true;
    }

    /// The first region to draw again among those `wanted`. The others wait.
    pub fn take_stale(&mut self, wanted: impl Fn(Region) -> bool) -> Option<Region> {
        let region = Region::ALL.into_iter().find(|it| self.stale[*it as usize] && wanted(*it))?;
        self.stale[region as usize] = false;
        Some(region)
    }

    pub fn show(&mut self, update: ViewUpdate) {
        let kind = std::mem::discriminant(&update);
        let known = self.shown.iter_mut().find(|shown| std::mem::discriminant(*shown) == kind);
        match known {
            Some(known) if *known == update => return,
            Some(known) => known.clone_from(&update),
            None => self.shown.push(update.clone()),
        }
        self.view.update(update);
    }

    pub fn leave(&self) {
        self.view.update(ViewUpdate::LeaveApp);
    }
}
