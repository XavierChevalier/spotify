use sillon_domain::MediaUri;

use super::item::{Listed, MediaItem};

enum Change {
    Put(MediaItem),
    Update(MediaItem),
    Drop(MediaUri),
}

impl Change {
    fn uri(&self) -> MediaUri {
        match self {
            Self::Put(item) | Self::Update(item) => item.uri(),
            Self::Drop(uri) => uri.clone(),
        }
    }
}

/// Local changes made while listings are being downloaded. The pages may have been read before
/// them, so they are applied again on top of the result.
#[derive(Default)]
pub(super) struct Journal(Vec<Change>);

impl Journal {
    pub fn put(&mut self, item: MediaItem) {
        self.forget(&item.uri());
        self.0.push(Change::Put(item));
    }

    pub fn drop(&mut self, uri: MediaUri) {
        self.forget(&uri);
        self.0.push(Change::Drop(uri));
    }

    /// New description of an item, wherever it stands. Changes nothing if it is not there.
    pub fn update(&mut self, item: MediaItem) {
        let uri = item.uri();
        match self.0.iter_mut().find(|change| change.uri() == uri) {
            Some(Change::Put(known) | Change::Update(known)) => *known = item,
            Some(Change::Drop(_)) => {}
            None => self.0.push(Change::Update(item)),
        }
    }

    /// The change was undone: what the service says is right again.
    pub fn forget(&mut self, uri: &MediaUri) {
        self.0.retain(|change| change.uri() != *uri);
    }

    pub fn apply<T: Listed>(&self, items: &mut Vec<T>) {
        for change in &self.0 {
            match change {
                Change::Put(item) | Change::Update(item) => {
                    let Some(item) = T::from_item(item) else { continue };
                    let uri = item.uri();
                    if let Some(known) = items.iter_mut().find(|other| other.uri() == uri) {
                        *known = item.clone();
                    } else if matches!(change, Change::Put(_)) {
                        items.insert(0, item.clone());
                    }
                }
                Change::Drop(uri) => items.retain(|item| item.uri() != *uri),
            }
        }
    }
}
