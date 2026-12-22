//! Artwork on its way from the network to the screen.
//!
//! Slint asks for an image while it evaluates a binding, so the answer must be immediate: the
//! decoded image if it is there, an empty one otherwise. Fetching and decoding happen elsewhere;
//! when an image arrives, a counter grows and the bindings ask again.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
    sync::Arc,
};

use sillon_application::ports::ArtworkSource;
use slint::{
    Color, ComponentHandle, Global, Image, Rgba8Pixel, SharedPixelBuffer, SharedString,
};

use crate::{
    generated::{AppWindow, Covers},
    tint,
};

/// About 40 MB of decoded images: several screens of small ones and a few large ones.
const CAPACITY_BYTES: usize = 40 << 20;

type Pixels = SharedPixelBuffer<Rgba8Pixel>;

struct Entry {
    image: Image,
    tint: Color,
    bytes: usize,
}

/// Decoded images, bounded. Evicts the least recently inserted first: covers come back from the
/// disk in milliseconds, so tracking each use would cost more than it saves.
struct Store {
    entries: HashMap<SharedString, Entry>,
    order: VecDeque<SharedString>,
    /// On their way: not asked for twice.
    pending: HashSet<SharedString>,
    bytes: usize,
    capacity: usize,
}

impl Store {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            pending: HashSet::new(),
            bytes: 0,
            capacity,
        }
    }

    fn insert(&mut self, url: SharedString, image: Image, tint: Color) {
        let size = image.size();
        let bytes = 4 * size.width as usize * size.height as usize;
        self.pending.remove(&url);
        if let Some(previous) = self.entries.insert(url.clone(), Entry { image, tint, bytes }) {
            self.bytes -= previous.bytes;
        } else {
            self.order.push_back(url);
        }
        self.bytes += bytes;
        while self.bytes > self.capacity && self.order.len() > 1 {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.bytes -= entry.bytes;
            }
        }
    }
}

pub fn install(window: &AppWindow, source: Arc<dyn ArtworkSource>) {
    let store = Rc::new(RefCell::new(Store::new(CAPACITY_BYTES)));
    let covers = Covers::get(window);

    let weak = window.as_weak();
    covers.on_get({
        let store = store.clone();
        move |url, _generation| {
            if let Some(entry) = store.borrow().entries.get(&url) {
                return entry.image.clone();
            }
            if store.borrow_mut().pending.insert(url.clone()) {
                let weak = weak.clone();
                let key = url.clone();
                source.request(&url, Box::new(move |bytes| deliver(&weak, key, bytes.as_deref())));
            }
            Image::default()
        }
    });

    let weak = window.as_weak();
    covers.on_arrived({
        let store = store.clone();
        move |url, image, tint| {
            store.borrow_mut().insert(url, image, tint);
            if let Some(window) = weak.upgrade() {
                let covers = Covers::get(&window);
                covers.set_generation(covers.get_generation().wrapping_add(1));
            }
        }
    });

    // Asked again the next time it is drawn, for example once the network is back.
    covers.on_failed({
        let store = store.clone();
        move |url| {
            store.borrow_mut().pending.remove(&url);
        }
    });

    covers.on_tint(move |url, _generation, fallback| {
        store.borrow().entries.get(&url).map_or(fallback, |entry| entry.tint)
    });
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
        for url in ["a", "b", "c", "d"] {
            store.insert(url.into(), square(10), Color::default());
        }
        assert!(!store.entries.contains_key("a"));
        assert!(["b", "c", "d"].iter().all(|url| store.entries.contains_key(*url)));
        assert_eq!(store.bytes, 3 * 4 * 100);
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
        assert_eq!((store.bytes, store.order.len()), (4 * 400, 1));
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
