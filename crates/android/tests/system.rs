//! Drives the JNI ports against a real JVM and a Java double of `Platform.kt`.
#![cfg(not(target_os = "android"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, OnceLock},
    time::Duration,
};

use jni::{InitArgsBuilder, JNIVersion, JavaVM, jni_sig, jni_str, objects::JString, refs::Global};
use sillon::system::{Platform, System, SystemMediaSession};
use sillon_application::account::SECRET_NAMES;
use sillon_application::ports::{
    ArtworkFiles, BrowserLauncher, MediaSession, MediaSessionState, PlayerAppLauncher, PortError,
    Secret, SecretStore, SessionActivity,
};

/// One JVM per process: the JNI allows no more.
fn vm() -> &'static JavaVM {
    static VM: OnceLock<JavaVM> = OnceLock::new();
    VM.get_or_init(|| {
        let classes = Path::new(env!("CARGO_TARGET_TMPDIR")).join("java");
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/java/app/sillon/player/Platform.java");
        let compiled =
            Command::new("javac").arg("-d").arg(&classes).arg(source).status().expect("a JDK");
        assert!(compiled.success());
        let arguments = InitArgsBuilder::new()
            .version(JNIVersion::V1_8)
            .option(format!("-Djava.class.path={}", classes.display()))
            .option(format!("-Dsillon.secret.names={}", secret_names_rule()))
            .build()
            .unwrap();
        JavaVM::new(arguments).unwrap()
    })
}

/// The names `SecretVault.kt` accepts.
fn secret_names_rule() -> &'static str {
    let vault = include_str!("../../../android/app/src/main/java/app/sillon/player/SecretVault.kt");
    let rule = vault
        .split_once("val NAMES = Regex(\"\"\"")
        .and_then(|(_, rest)| rest.split_once("\"\"\""));
    rule.expect("the rule about names").0
}

struct Fixture {
    system: Arc<System>,
    double: Global<Platform<'static>>,
}

impl Fixture {
    fn new() -> Self {
        let vm = vm();
        let (platform, double) = vm
            .attach_current_thread(|env| -> jni::errors::Result<_> {
                let class = env.load_class(jni_str!("app.sillon.player.Platform"))?;
                let object = env.new_object(&class, jni_sig!(() -> ()), &[])?;
                let platform = env.cast_local::<Platform<'_>>(object)?;
                Ok((env.new_global_ref(&platform)?, env.new_global_ref(&platform)?))
            })
            .unwrap();
        Self { system: Arc::new(System::new(vm.clone(), platform)), double }
    }

    fn journal(&self) -> String {
        vm().attach_current_thread(|env| -> jni::errors::Result<_> {
            let text = env
                .call_method(
                    &self.double,
                    jni_str!("journal"),
                    jni_sig!(() -> java.lang.String),
                    &[],
                )?
                .l()?;
            env.cast_local::<JString<'_>>(text)?.try_to_string(env)
        })
        .unwrap()
    }
}

struct Artwork;

impl ArtworkFiles for Artwork {
    fn path(&self, url: &str) -> Option<PathBuf> {
        (url == "https://covers.test/a").then(|| "/covers/a.jpg".into())
    }
}

#[test]
fn a_secret_comes_back_as_it_was_saved_until_it_is_deleted() {
    let system = Fixture::new().system;
    let secret = Secret::new("jeton-é-✓");

    assert_eq!(system.load("refresh"), Ok(None));
    system.save("refresh", &secret).unwrap();
    assert_eq!(system.load("refresh"), Ok(Some(secret)));
    system.delete("refresh").unwrap();
    assert_eq!(system.load("refresh"), Ok(None));
    assert_eq!(system.delete("refresh"), Ok(()), "deleting twice is fine");
}

#[test]
fn every_secret_of_the_app_has_a_name_the_vault_accepts() {
    let system = Fixture::new().system;
    for name in SECRET_NAMES {
        system.save(name, &Secret::new("x")).unwrap();
        assert_eq!(system.load(name), Ok(Some(Secret::new("x"))), "{name}");
        system.delete(name).unwrap();
    }
    for name in ["../escape", "a/b", "..", "", ".hidden"] {
        assert!(system.save(name, &Secret::new("x")).is_err(), "{name:?}");
    }
}

#[test]
fn a_secret_refused_by_the_keystore_is_an_error() {
    let system = Fixture::new().system;
    assert!(matches!(system.save("refused", &Secret::new("x")), Err(PortError::Storage(_))));
}

#[test]
fn what_android_cannot_open_is_reported_as_unsupported() {
    let fixture = Fixture::new();
    assert_eq!(fixture.system.open("https://accounts.test/authorize?a=1&b=2"), Ok(()));
    assert_eq!(fixture.system.open("nothing:"), Err(PortError::Unsupported));
    assert_eq!(fixture.system.launch(), Err(PortError::Unsupported));
    assert_eq!(fixture.journal(), "open https://accounts.test/authorize?a=1&b=2\nopen nothing:\n");
}

#[test]
fn the_media_session_receives_the_track_with_its_artwork_when_it_is_on_the_device() {
    let fixture = Fixture::new();
    let session = SystemMediaSession::new(fixture.system.clone(), Arc::new(Artwork));
    let state = MediaSessionState {
        title: "Marée".into(),
        artist: "Ondine".into(),
        album: "Salins".into(),
        artwork_url: Some("https://covers.test/a".into()),
        duration: Duration::from_millis(185_250),
        position: Duration::from_secs(61),
        activity: SessionActivity::Playing,
        ..Default::default()
    };

    session.publish(Some(&state));
    session.publish(Some(&MediaSessionState {
        artwork_url: Some("https://covers.test/missing".into()),
        activity: SessionActivity::Paused,
        liked: true,
        ..state
    }));
    session.publish(None);

    assert_eq!(
        fixture.journal(),
        "Marée|Ondine|Salins|/covers/a.jpg|185250|61000|0|false\n\
         Marée|Ondine|Salins|null|185250|61000|3|true\n\
         end\n"
    );
}

#[test]
fn both_sides_agree_on_the_rank_of_each_activity() {
    let kotlin =
        include_str!("../../../android/app/src/main/java/app/sillon/player/PlaybackService.kt");
    let body = kotlin.split_once("enum class SessionActivity {").unwrap().1;
    let body = body.split_once(';').unwrap().0;
    let names: Vec<_> = body
        .lines()
        .map(|line| line.trim().trim_end_matches(','))
        .filter(|line| !line.is_empty() && line.chars().all(char::is_uppercase))
        .collect();
    let fixture = Fixture::new();
    let session = SystemMediaSession::new(fixture.system.clone(), Arc::new(Artwork));
    for (activity, name) in [
        (SessionActivity::Playing, "PLAYING"),
        (SessionActivity::Loading, "LOADING"),
        (SessionActivity::Interrupted, "INTERRUPTED"),
        (SessionActivity::Paused, "PAUSED"),
    ] {
        session.publish(Some(&MediaSessionState { activity, ..Default::default() }));
        let journal = fixture.journal();
        let sent = journal.lines().last().unwrap().split('|').nth(6).unwrap().to_owned();
        assert_eq!(names.get(sent.parse::<usize>().unwrap()), Some(&name));
    }
}

#[test]
fn a_java_exception_becomes_an_error_and_later_calls_still_work() {
    let system = Fixture::new().system;
    assert!(matches!(system.leave(), Err(PortError::Protocol(_))));
    assert_eq!(system.language_tag(), Ok("fr-CA".into()));
    assert_eq!(system.animations_enabled(), Ok(false));
    assert_eq!(system.utc_offset_seconds(), Ok(-18_000));
}

#[test]
fn the_ports_work_from_any_thread() {
    let system = Fixture::new().system;
    let threads: Vec<_> = (0..4)
        .map(|index| {
            let system = system.clone();
            std::thread::spawn(move || {
                let name = format!("secret-{index}");
                let secret = Secret::new(name.clone());
                system.save(&name, &secret).unwrap();
                assert_eq!(system.load(&name), Ok(Some(secret)));
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}
