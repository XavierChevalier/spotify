//! What Kotlin calls: `NativeBridge.kt`, on the main thread of the app.

use std::sync::Arc;

use jni::{
    EnvUnowned,
    errors::{Error as JniError, LogErrorAndDefault},
    objects::{JClass, JString},
    sys::{jboolean, jint, jlong},
};
use parking_lot::Mutex;
use sillon_presentation::Intent;
use sillon_runtime::{Inbox, Mailbox, mailbox};

use crate::{
    command,
    system::{Platform, System},
};

/// Set by [`attach`](Java_app_sillon_player_NativeBridge_attach), which Kotlin calls before the
/// native thread exists: `android_main` always finds it.
struct Attached {
    system: Arc<System>,
    mailbox: Mailbox,
    /// Taken by `android_main`.
    inbox: Option<Inbox>,
}

static ATTACHED: Mutex<Option<Attached>> = Mutex::new(None);

/// What `android_main` starts from. `None` if Kotlin did not attach, or if it was already taken.
pub(crate) fn take() -> Option<(Arc<System>, Mailbox, Inbox)> {
    let mut attached = ATTACHED.lock();
    let attached = attached.as_mut()?;
    let inbox = attached.inbox.take()?;
    Some((attached.system.clone(), attached.mailbox.clone(), inbox))
}

fn with_mailbox(action: impl FnOnce(&Mailbox)) {
    let mailbox = ATTACHED.lock().as_ref().map(|attached| attached.mailbox.clone());
    if let Some(mailbox) = mailbox {
        action(&mailbox);
    }
}

#[allow(unsafe_code, reason = "Java finds the function by its name")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sillon_player_NativeBridge_attach<'local>(
    mut env: EnvUnowned<'local>,
    _bridge: JClass<'local>,
    platform: Platform<'local>,
) {
    env.with_env(|env| -> Result<(), JniError> {
        let system = Arc::new(System::new(env.get_java_vm()?, env.new_global_ref(&platform)?));
        let (mailbox, inbox) = mailbox();
        *ATTACHED.lock() = Some(Attached { system, mailbox, inbox: Some(inbox) });
        Ok(())
    })
    .resolve::<LogErrorAndDefault>();
}

#[allow(unsafe_code, reason = "Java finds the function by its name")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sillon_player_NativeBridge_onCommand<'local>(
    _env: EnvUnowned<'local>,
    _bridge: JClass<'local>,
    code: jint,
    value: jlong,
) {
    match command::decode(code, value) {
        Some(command) => with_mailbox(|mailbox| mailbox.send(Intent::Media(command))),
        None => log::warn!("unknown command {code}"),
    }
}

#[allow(unsafe_code, reason = "Java finds the function by its name")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sillon_player_NativeBridge_onRedirect<'local>(
    mut env: EnvUnowned<'local>,
    _bridge: JClass<'local>,
    url: JString<'local>,
) {
    env.with_env(|env| -> Result<(), JniError> {
        let url = url.try_to_string(env)?;
        with_mailbox(|mailbox| {
            // The address holds a sign-in code: it never goes to the logs.
            if !mailbox.deliver_redirect(url) {
                log::info!("a redirect nobody waited for was ignored");
            }
        });
        Ok(())
    })
    .resolve::<LogErrorAndDefault>();
}

#[allow(unsafe_code, reason = "Java finds the function by its name")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sillon_player_NativeBridge_onConnectivity<'local>(
    _env: EnvUnowned<'local>,
    _bridge: JClass<'local>,
    online: jboolean,
) {
    with_mailbox(|mailbox| mailbox.send(Intent::Online(online)));
}

#[allow(unsafe_code, reason = "Java finds the function by its name")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_sillon_player_NativeBridge_onBack<'local>(
    _env: EnvUnowned<'local>,
    _bridge: JClass<'local>,
) {
    with_mailbox(|mailbox| mailbox.send(Intent::Back));
}
