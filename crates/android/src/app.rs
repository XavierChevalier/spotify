//! Starts Sillon in the window Android gives.

use std::{error::Error, rc::Rc, sync::Arc};

use log::LevelFilter;
use sillon_audio::output::CpalOutput;
use sillon_presentation::Intent;
use sillon_runtime::{Core, Discreet, Endpoints, Inbox, Mailbox, Platform};
use sillon_ui::{Dispatch, Ui};
use slint::android::{
    AndroidApp,
    android_activity::{MainEvent, PollEvent},
};

use crate::{
    bridge,
    system::{System, SystemMediaSession},
};

#[allow(unsafe_code, reason = "called by the system under this name")]
#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    start_logging();
    match bridge::take() {
        Some((system, mailbox, inbox)) => {
            if let Err(error) = run(app, &system, &mailbox, inbox) {
                log::error!("Sillon stopped: {error}");
            }
        }
        None => log::error!("the activity did not attach"),
    }
    // The activity is gone, and Slint cannot open a second window in the same process: the next
    // start has to find a new one.
    std::process::exit(0);
}

fn start_logging() {
    let most = if cfg!(debug_assertions) { LevelFilter::Debug } else { LevelFilter::Info };
    let config = android_logger::Config::default().with_tag("Sillon").with_max_level(most);
    let logger = Box::new(Discreet(android_logger::AndroidLogger::new(config)));
    // An error means that a logger is already there, which cannot be: the process is new.
    if log::set_boxed_logger(logger).is_ok() {
        log::set_max_level(most);
    }
}

fn run(
    app: AndroidApp,
    system: &Arc<System>,
    mailbox: &Mailbox,
    inbox: Inbox,
) -> Result<(), Box<dyn Error>> {
    let lifecycle = mailbox.clone();
    slint::android::init_with_event_listener(app, move |event| match event {
        PollEvent::Main(MainEvent::Resume { .. }) => lifecycle.send(Intent::Resumed),
        PollEvent::Main(MainEvent::Stop) => lifecycle.send(Intent::Paused),
        _ => {}
    })?;

    let core = Core::open(platform(system)?, Endpoints::default())?;
    let user = mailbox.clone();
    let language = system.language_tag().unwrap_or_default();
    let dispatch: Dispatch = Rc::new(move |intent| user.send(intent));
    let ui = Ui::new(&dispatch, core.artwork(), &language)?;
    ui.reduce_motion(!system.animations_enabled().unwrap_or(true));
    let phone = system.clone();
    let view = ui.view(move || {
        if let Err(error) = phone.leave() {
            log::warn!("Sillon stays in front: {error}");
        }
    });
    let running = core.launch(inbox, Arc::new(view))?;
    ui.run()?;
    drop(running);
    Ok(())
}

fn platform(system: &Arc<System>) -> Result<Platform, Box<dyn Error>> {
    let session = system.clone();
    let clock = system.clone();
    Ok(Platform {
        files: system.files_path()?,
        cache: system.cache_path()?,
        secrets: system.clone(),
        browser: system.clone(),
        player_app: system.clone(),
        media_session: Box::new(move |artwork| Arc::new(SystemMediaSession::new(session, artwork))),
        output: Box::new(CpalOutput::new()),
        utc_offset_seconds: Arc::new(move || clock.utc_offset_seconds().unwrap_or(0)),
    })
}
