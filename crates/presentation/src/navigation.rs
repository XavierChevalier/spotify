use crate::{Route, Tab};

/// Where the user is: a stack of pages per tab, and what covers them.
#[derive(Debug, Default)]
pub struct Navigation {
    tab: Tab,
    stacks: [Vec<Route>; Tab::ALL.len()],
    player: bool,
    queue: bool,
    lyrics: bool,
}

/// What going back did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Back {
    Closed,
    /// Nothing was left to close.
    Leave,
}

impl Navigation {
    pub const fn tab(&self) -> Tab {
        self.tab
    }

    pub fn page(&self) -> Option<&Route> {
        self.stack().last()
    }

    pub fn depth(&self) -> usize {
        self.stack().len()
    }

    pub const fn is_player_open(&self) -> bool {
        self.player
    }

    pub const fn is_queue_open(&self) -> bool {
        self.queue
    }

    pub const fn is_lyrics_open(&self) -> bool {
        self.lyrics
    }

    /// Selecting the current tab goes back to its first page.
    pub fn select(&mut self, tab: Tab) {
        if self.tab == tab {
            self.stack_mut().clear();
        }
        self.tab = tab;
        self.set_player(false);
    }

    /// Shows a page on top of the current tab, and uncovers it.
    pub fn open(&mut self, route: Route) {
        self.set_player(false);
        if self.page() != Some(&route) {
            self.stack_mut().push(route);
        }
    }

    /// The queue and the lyrics lie on the player: they leave with it.
    pub const fn set_player(&mut self, open: bool) {
        self.player = open;
        if !open {
            self.queue = false;
            self.lyrics = false;
        }
    }

    pub const fn set_queue(&mut self, open: bool) {
        self.queue = open;
    }

    pub const fn set_lyrics(&mut self, open: bool) {
        self.lyrics = open;
    }

    /// Closes the topmost thing. The first page of another tab leads to the first tab.
    pub fn back(&mut self) -> Back {
        if self.lyrics {
            self.lyrics = false;
        } else if self.queue {
            self.queue = false;
        } else if self.player {
            self.player = false;
        } else if self.stack_mut().pop().is_some() {
        } else if self.tab == Tab::default() {
            return Back::Leave;
        } else {
            self.tab = Tab::default();
        }
        Back::Closed
    }

    /// Closes every occurrence of a page that no longer exists.
    pub fn forget(&mut self, route: &Route) {
        for stack in &mut self.stacks {
            stack.retain(|other| other != route);
            stack.dedup();
        }
    }

    const fn stack(&self) -> &Vec<Route> {
        &self.stacks[self.tab as usize]
    }

    const fn stack_mut(&mut self) -> &mut Vec<Route> {
        &mut self.stacks[self.tab as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(id: &str) -> Route {
        Route::Album(id.into())
    }

    #[test]
    fn each_tab_keeps_its_own_pages() {
        let mut navigation = Navigation::default();
        navigation.open(album("a"));
        navigation.select(Tab::Library);
        assert_eq!(navigation.page(), None);
        navigation.open(Route::LikedTracks);
        navigation.select(Tab::Listen);
        assert_eq!((navigation.page(), navigation.depth()), (Some(&album("a")), 1));
    }

    #[test]
    fn selecting_the_current_tab_goes_to_its_first_page() {
        let mut navigation = Navigation::default();
        navigation.open(album("a"));
        navigation.open(album("b"));
        navigation.select(Tab::Listen);
        assert_eq!(navigation.page(), None);
    }

    #[test]
    fn opening_the_page_on_screen_does_not_stack_it_twice() {
        let mut navigation = Navigation::default();
        navigation.open(album("a"));
        navigation.open(album("a"));
        assert_eq!(navigation.depth(), 1);
    }

    #[test]
    fn a_page_opened_from_the_player_uncovers_the_tab() {
        let mut navigation = Navigation::default();
        navigation.set_player(true);
        navigation.set_queue(true);
        navigation.open(album("a"));
        assert!(!navigation.is_player_open() && !navigation.is_queue_open());
    }

    #[test]
    fn back_closes_one_thing_at_a_time_then_leaves() {
        let mut navigation = Navigation::default();
        navigation.select(Tab::Search);
        navigation.open(album("a"));
        navigation.set_player(true);
        navigation.set_lyrics(true);

        assert_eq!(navigation.back(), Back::Closed);
        assert!(!navigation.is_lyrics_open() && navigation.is_player_open());
        assert_eq!(navigation.back(), Back::Closed);
        assert!(!navigation.is_player_open() && navigation.depth() == 1);
        assert_eq!(navigation.back(), Back::Closed);
        assert_eq!((navigation.depth(), navigation.tab()), (0, Tab::Search));
        assert_eq!(navigation.back(), Back::Closed);
        assert_eq!(navigation.tab(), Tab::Listen);
        assert_eq!(navigation.back(), Back::Leave);
    }

    #[test]
    fn a_deleted_page_leaves_every_tab() {
        let mut navigation = Navigation::default();
        navigation.open(album("a"));
        navigation.open(album("gone"));
        navigation.open(album("a"));
        navigation.select(Tab::Library);
        navigation.open(album("gone"));
        navigation.forget(&album("gone"));
        assert_eq!(navigation.depth(), 0);
        navigation.select(Tab::Listen);
        assert_eq!((navigation.page(), navigation.depth()), (Some(&album("a")), 1));
    }
}
