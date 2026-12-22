//! Artwork on its way from the network to the screen.
//!
//! Slint asks for an image while it evaluates a binding, so the answer must be immediate: the
//! decoded image if it is there, an empty one otherwise. Fetching and decoding happen elsewhere;
//! when an image arrives, a counter grows and the bindings ask again.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use sillon_application::ports::ArtworkSource;
use slint::{
    Color, ComponentHandle, Global, Image, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer,
    TimerMode,
};

use crate::{
    generated::{AppWindow, Covers, Shell},
    tint,
};

/// About 40 MB of decoded images: several screens of small ones and a few large ones.
const CAPACITY_BYTES: usize = 40 << 20;

/// Before asking again for what could not be had, when the network is not what is missing. Doubles
/// as long as nothing comes: some images are gone for good.
const RETRY_DELAY: Duration = Duration::from_secs(30);
/// Doubled at most this many times: about half an hour.
const MOST_DOUBLINGS: u32 = 6;

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

struct Entry {
    image: Image,
    tint: Color,
    bytes: usize,
    /// Generation of the last drawing that used it.
    used: i32,
}

/// Decoded images, bounded. Drops first those that have not been drawn for the longest time.
struct Store {
    entries: HashMap<SharedString, Entry>,
    /// On their way: not asked for twice.
    pending: HashSet<SharedString>,
    /// Could not be had: not asked for again before `retry`.
    failed: HashSet<SharedString>,
    /// How many times what failed was asked for again since the last image arrived.
    retries: u32,
    bytes: usize,
    capacity: usize,
    /// Generation of the last drawing.
    drawn: i32,
}

impl Store {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            pending: HashSet::new(),
            failed: HashSet::new(),
            retries: 0,
            bytes: 0,
            capacity,
            drawn: 0,
        }
    }

    /// The image if it is there, for a drawing of this generation.
    fn get(&mut self, url: &SharedString, generation: i32) -> Option<&Entry> {
        self.drawn = generation;
        let entry = self.entries.get_mut(url)?;
        entry.used = generation;
        Some(entry)
    }

    /// Whether to fetch an image that is not there.
    fn wants(&mut self, url: &SharedString) -> bool {
        !self.failed.contains(url) && self.pending.insert(url.clone())
    }

    fn insert(&mut self, url: SharedString, image: Image, tint: Color) {
        let size = image.size();
        let bytes = 4 * size.width as usize * size.height as usize;
        self.pending.remove(&url);
        self.retries = 0;
        let entry = Entry { image, tint, bytes, used: self.drawn };
        if let Some(previous) = self.entries.insert(url, entry) {
            self.bytes -= previous.bytes;
        }
        self.bytes += bytes;
        self.trim();
    }

    /// Images on screen stay, even when they are too many: a dropped one would be asked for again
    /// at once, and its return would drop another, without end.
    fn trim(&mut self) {
        while self.bytes > self.capacity {
            let idle = self.entries.iter().filter(|(_, entry)| entry.used != self.drawn);
            let Some((url, _)) = idle.min_by_key(|(_, entry)| entry.used) else { break };
            let url = url.clone();
            if let Some(entry) = self.entries.remove(&url) {
                self.bytes -= entry.bytes;
            }
        }
    }

    fn fail(&mut self, url: SharedString) {
        self.pending.remove(&url);
        self.failed.insert(url);
    }

    /// How long to wait before a retry. `None` when nothing has failed.
    fn retry_delay(&self) -> Option<Duration> {
        let delay = RETRY_DELAY * 2_u32.pow(self.retries.min(MOST_DOUBLINGS));
        (!self.failed.is_empty()).then_some(delay)
    }

    /// Lets what failed be asked for again. False when nothing had failed.
    fn retry(&mut self) -> bool {
        let any = !self.failed.is_empty();
        self.failed.clear();
        self.retries += 1;
        any
    }
}

pub fn install(window: &AppWindow, source: Arc<dyn ArtworkSource>) {
    let store = Rc::new(RefCell::new(Store::new(CAPACITY_BYTES)));
    let covers = Covers::get(window);

    let weak = window.as_weak();
    covers.on_get({
        let store = store.clone();
        move |url, generation| {
            if let Some(entry) = store.borrow_mut().get(&url, generation) {
                return entry.image.clone();
            }
            if store.borrow_mut().wants(&url) {
                let weak = weak.clone();
                let key = url.clone();
                source.request(&url, Box::new(move |bytes| deliver(&weak, key, bytes.as_deref())));
            }
            Image::default()
        }
    });

    let weak = window.as_weak();
    let timer = Rc::new(Timer::default());
    covers.on_arrived({
        let (store, timer) = (store.clone(), timer.clone());
        move |url, image, tint| {
            store.borrow_mut().insert(url, image, tint);
            if let Some(window) = weak.upgrade() {
                retry_later(&window, &timer, store.borrow().retry_delay());
                draw_again(&window);
            }
        }
    });

    let weak = window.as_weak();
    covers.on_failed({
        let store = store.clone();
        move |url| {
            store.borrow_mut().fail(url);
            if let Some(window) = weak.upgrade() {
                retry_later(&window, &timer, store.borrow().retry_delay());
            }
        }
    });

    let weak = window.as_weak();
    covers.on_retry({
        let store = store.clone();
        move || {
            let any = store.borrow_mut().retry();
            if let Some(window) = weak.upgrade().filter(|_| any) {
                draw_again(&window);
            }
        }
    });

    covers.on_tint(move |url, generation, fallback| {
        store.borrow_mut().get(&url, generation).map_or(fallback, |entry| entry.tint)
    });
}

/// Plans a retry in `delay`, unless one is already planned. A delay that got shorter replaces the
/// planned one: an image came, so the service answers again.
fn retry_later(window: &AppWindow, timer: &Timer, delay: Option<Duration>) {
    // Without network, its return decides: see `retry`.
    let Some(delay) = delay.filter(|_| !Shell::get(window).get_offline()) else { return };
    if !timer.running() || timer.interval() > delay {
        let weak = window.as_weak();
        timer.start(TimerMode::SingleShot, delay, move || {
            if let Some(window) = weak.upgrade() {
                retry(&window);
            }
        });
    }
}

/// Asks again for the covers on screen that could not be had.
pub fn retry(window: &AppWindow) {
    Covers::get(window).invoke_retry();
}

/// Every cover on screen asks for its image again.
fn draw_again(window: &AppWindow) {
    let covers = Covers::get(window);
    covers.set_generation(covers.get_generation().wrapping_add(1));
}

/// On a worker thread: decodes, then hands the result to the UI thread.
fn deliver(window: &slint::Weak<AppWindow>, url: SharedString, bytes: Option<&[u8]>) {
    let decoded = bytes.and_then(decode).map(|pixels| {
        let tint = tint::of(pixels.as_slice());
        (pixels, tint)
    });
    // An error means that the event loop has ended.
    let _ = window.upgrade_in_event_loop(move |window| {
        let covers = Covers::get(&window);
        match decoded {
            Some((pixels, tint)) => covers.invoke_arrived(url, Image::from_rgba8(pixels), tint),
            None => covers.invoke_failed(url),
        }
    });
}

/// `None` when the bytes are not an image, or an unreasonably large one.
fn decode(bytes: &[u8]) -> Option<Pixels> {
    let mut reader =
        image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4_096);
    limits.max_image_height = Some(4_096);
    limits.max_alloc = Some(80 << 20);
    reader.limits(limits);
    let image = reader.decode().ok()?.into_rgba8();
    Some(SharedPixelBuffer::clone_from_slice(image.as_raw(), image.width(), image.height()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(side: u32) -> Image {
        Image::from_rgba8(SharedPixelBuffer::new(side, side))
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(width, height, image::Rgba([200, 90, 40, 255]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encoding to memory");
        bytes.into_inner()
    }

    #[test]
    fn the_store_stays_within_its_capacity_and_drops_the_oldest() {
        let mut store = Store::new(3 * 4 * 100);
        for (generation, url) in (0..).zip(["a", "b", "c", "d"]) {
            assert!(store.get(&url.into(), generation).is_none());
            store.insert(url.into(), square(10), Color::default());
        }
        assert!(!store.entries.contains_key("a"));
        assert!(["b", "c", "d"].iter().all(|url| store.entries.contains_key(*url)));
        assert_eq!(store.bytes, 3 * 4 * 100);
    }

    #[test]
    fn images_on_screen_stay_even_when_they_are_too_many() {
        let on_screen = ["a", "b", "c", "d"].map(SharedString::from);
        let mut store = Store::new(2 * 4 * 100);
        store.insert("gone".into(), square(10), Color::default());
        for generation in 1..10 {
            for url in &on_screen {
                if store.get(url, generation).is_none() && store.wants(url) {
                    assert!(generation < 5, "{url} was dropped and is asked for again");
                    store.insert(url.clone(), square(10), Color::default());
                    // Drawn again only once, after several arrivals.
                    break;
                }
            }
        }
        assert!(on_screen.iter().all(|url| store.entries.contains_key(url)));
        assert!(!store.entries.contains_key("gone"));

        // Another page: the store is within its bounds again.
        store.get(&"other".into(), 10);
        store.insert("other".into(), square(10), Color::default());
        assert_eq!(store.bytes, 2 * 4 * 100);
    }

    #[test]
    fn an_image_that_failed_waits_for_a_retry() {
        let url = SharedString::from("a");
        let mut store = Store::new(10_000);
        assert!(!store.retry(), "nothing to ask for");
        assert!(store.wants(&url));
        assert!(!store.wants(&url), "it is on its way");
        store.fail(url.clone());
        assert!(!store.wants(&url));
        assert!(store.retry());
        assert!(store.wants(&url));
    }

    #[test]
    fn an_image_that_never_comes_is_asked_for_less_and_less() {
        let mut store = Store::new(10_000);
        assert_eq!(store.retry_delay(), None, "nothing is missing");
        let mut miss = || {
            store.fail("gone".into());
            let delay = store.retry_delay().expect("something is missing");
            store.retry();
            delay
        };
        assert_eq!([miss(), miss(), miss()], [RETRY_DELAY, RETRY_DELAY * 2, RETRY_DELAY * 4]);
        let longest = (0..50).map(|_| miss()).max();
        assert!(longest < Some(Duration::from_hours(1)));
        store.fail("gone".into());
        store.insert("a".into(), square(10), Color::default());
        assert_eq!(store.retry_delay(), Some(RETRY_DELAY), "the service answers");
    }

    #[test]
    fn an_image_larger_than_the_store_is_still_shown() {
        let mut store = Store::new(10);
        store.insert("large".into(), square(50), Color::default());
        assert!(store.entries.contains_key("large"));
    }

    #[test]
    fn replacing_an_image_counts_it_once() {
        let mut store = Store::new(10_000);
        store.insert("a".into(), square(10), Color::default());
        store.insert("a".into(), square(20), Color::default());
        assert_eq!((store.bytes, store.entries.len()), (4 * 400, 1));
    }

    #[test]
    fn decodes_an_image_and_refuses_what_is_not_one() {
        let pixels = decode(&png(6, 4)).expect("a valid image");
        assert_eq!((pixels.width(), pixels.height()), (6, 4));
        assert!(decode(b"<html>captive portal</html>").is_none());
        assert!(decode(&[]).is_none());
        assert!(decode(&png(5_000, 1)).is_none(), "unreasonable size");
    }
}
