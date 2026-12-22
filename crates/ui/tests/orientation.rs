//! The pages have one layout, for a phone held upright. Lying on its side, the player would leave
//! its buttons out of the screen: the system must not turn the window.
#![allow(clippy::expect_used)]

use std::{fs, path::Path};

#[test]
fn the_android_window_stays_upright() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("../../android/app/src/main/AndroidManifest.xml"))
        .expect("the Android manifest");
    let activity = manifest.split_once("<activity").expect("an activity").1;
    let attributes = activity.split_once('>').expect("the end of the tag").0;
    assert!(attributes.contains("android:screenOrientation=\"portrait\""), "{attributes}");
}
