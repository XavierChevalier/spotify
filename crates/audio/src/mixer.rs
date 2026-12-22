//! The mixing core: joins tracks and applies the effects. No thread, no clock, no I/O.

use std::f32::consts::FRAC_PI_2;

use sillon_application::ports::AudioSettings;

use crate::{
    dsp::{Equalizer, Ramp},
    pcm::{CHANNELS, MIX_RATE, db_to_gain, frames_in},
};

/// Longest crossfade the settings may ask for.
const MAX_CROSSFADE_SECONDS: u64 = 12;

/// One track, as stereo samples at [`MIX_RATE`].
pub trait Source {
    /// Frames that can be read right now. Zero while the track is loading, or once it is over.
    fn available(&self) -> usize;

    /// Fills `out`. Never called for more than [`available`](Self::available) frames.
    fn read(&mut self, out: &mut [f32]);

    /// The last frame was read.
    fn is_over(&self) -> bool;

    /// Nothing more will come, although the end was not reached.
    fn is_cut_short(&self) -> bool {
        false
    }

    /// Frames from here to the end, when known.
    fn remaining(&self) -> Option<u64>;

    /// Frames of the whole track, when known.
    fn length(&self) -> Option<u64>;

    fn normalization_db(&self) -> Option<f32>;
}

/// Result of [`Mixer::render`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rendered {
    /// Frames written. Fewer than asked when the current track is late or [over](Source::is_over)
    /// with nothing ready to follow it.
    pub frames: usize,
    /// Frame at which the prepared track became the current one.
    pub joined_at: Option<usize>,
}

/// Plays a current track, then the prepared one: without any gap, or overlapped.
#[derive(Debug)]
pub struct Mixer<S> {
    current: Option<Deck<S>>,
    next: Option<Deck<S>>,
    /// Track on its way out during a crossfade.
    leaving: Option<Leaving<S>>,
    crossfade: u64,
    normalize: bool,
    /// 0.0: stereo, 1.0: both sides play the same thing.
    mono: Ramp,
    equalizer: Equalizer,
    scratch: Vec<f32>,
}

#[derive(Debug)]
struct Deck<S> {
    source: S,
    gain: Ramp,
    started: bool,
}

#[derive(Debug)]
struct Leaving<S> {
    deck: Deck<S>,
    done: u64,
    length: u64,
}

impl<S: Source> Leaving<S> {
    /// Nothing is left to hear of it: the other track finishes its entrance alone.
    fn is_silent(&self) -> bool {
        self.deck.source.is_over() || self.deck.source.is_cut_short()
    }
}

impl<S: Source> Deck<S> {
    fn new(source: S) -> Self {
        Self { source, gain: Ramp::new(1.0, MIX_RATE), started: false }
    }

    fn read(&mut self, normalize: bool, out: &mut [f32]) {
        let gain = match self.source.normalization_db() {
            Some(db) if normalize => db_to_gain(db),
            _ => 1.0,
        };
        // Changing the setting is smoothed; the first note of a track is not.
        if self.started {
            self.gain.set_target(gain);
        } else {
            self.gain.jump_to(gain);
            self.started = true;
        }
        self.source.read(out);
        self.gain.apply(out);
    }
}

impl<S: Source> Mixer<S> {
    pub fn new(settings: &AudioSettings) -> Self {
        let mut mixer = Self {
            current: None,
            next: None,
            leaving: None,
            crossfade: 0,
            normalize: false,
            mono: Ramp::new(0.0, MIX_RATE),
            equalizer: Equalizer::new(MIX_RATE),
            scratch: Vec::new(),
        };
        mixer.configure(settings);
        mixer.mono.jump_to(if settings.mono { 1.0 } else { 0.0 });
        mixer.equalizer.reset();
        mixer
    }

    /// Takes effect on the audio rendered from now on, without a click.
    pub fn configure(&mut self, settings: &AudioSettings) {
        let longest = std::time::Duration::from_secs(MAX_CROSSFADE_SECONDS);
        self.crossfade = frames_in(settings.crossfade.min(longest), MIX_RATE);
        self.normalize = settings.normalize;
        self.mono.set_target(if settings.mono { 1.0 } else { 0.0 });
        self.equalizer.set_curve(&settings.equalizer);
    }

    /// Plays `source` right now, instead of everything else.
    pub fn play(&mut self, source: S) {
        self.clear();
        self.current = Some(Deck::new(source));
    }

    pub fn clear(&mut self) {
        self.next = None;
        self.current = None;
        self.cut();
    }

    /// Call after moving the current source to another position: what was heard before must not
    /// echo in what comes now.
    pub fn cut(&mut self) {
        self.leaving = None;
        self.equalizer.reset();
    }

    pub fn set_next(&mut self, source: Option<S>) {
        self.next = source.map(Deck::new);
    }

    pub fn take_current(&mut self) -> Option<S> {
        self.current.take().map(|deck| deck.source)
    }

    pub fn take_next(&mut self) -> Option<S> {
        self.next.take().map(|deck| deck.source)
    }

    pub fn current(&self) -> Option<&S> {
        self.current.as_ref().map(|deck| &deck.source)
    }

    pub fn current_mut(&mut self) -> Option<&mut S> {
        self.current.as_mut().map(|deck| &mut deck.source)
    }

    pub fn next(&self) -> Option<&S> {
        self.next.as_ref().map(|deck| &deck.source)
    }

    /// Every loaded track, the most urgent first.
    pub fn sources_mut(&mut self) -> impl Iterator<Item = &mut S> {
        self.current
            .iter_mut()
            .chain(self.leaving.as_mut().map(|leaving| &mut leaving.deck))
            .chain(&mut self.next)
            .map(|deck| &mut deck.source)
    }

    /// Fills `out` (interleaved stereo) with what comes next.
    pub fn render(&mut self, out: &mut [f32]) -> Rendered {
        let mut rendered = Rendered::default();
        let wanted = out.len() / CHANNELS;
        while rendered.frames < wanted {
            if self.join_if_due() {
                rendered.joined_at = Some(rendered.frames);
            }
            let frames = self.uniform_frames().min(wanted - rendered.frames);
            if frames == 0 {
                break;
            }
            let start = rendered.frames * CHANNELS;
            self.render_uniform(&mut out[start..start + frames * CHANNELS]);
            rendered.frames += frames;
        }
        self.apply_effects(&mut out[..rendered.frames * CHANNELS]);
        rendered
    }

    /// Moves to the next track when it is time to. Returns whether it did.
    fn join_if_due(&mut self) -> bool {
        let Some(current) = &self.current else { return false };
        if current.source.is_over() {
            self.leaving = None;
            return self.is_next_ready() && self.promote_next().is_some();
        }
        let due = self.frames_before_crossfade() == Some(0);
        let length = self.crossfade_length();
        if due && let Some(deck) = self.promote_next() {
            self.leaving = Some(Leaving { deck, done: 0, length });
        }
        due
    }

    /// Replaces the current track by the next one, if any, and returns the former.
    fn promote_next(&mut self) -> Option<Deck<S>> {
        let next = self.next.take()?;
        self.current.replace(next)
    }

    fn is_next_ready(&self) -> bool {
        let next = self.next.as_ref().map(|deck| &deck.source);
        next.is_some_and(|next| next.available() > 0 || next.is_over())
    }

    /// `None` when no crossfade can start: none wanted, or the next track is not ready.
    fn frames_before_crossfade(&self) -> Option<u64> {
        let length = self.crossfade_length();
        if !self.is_next_ready() || length == 0 || self.leaving.is_some() {
            return None;
        }
        Some(self.current.as_ref()?.source.remaining()?.saturating_sub(length))
    }

    /// A crossfade never covers more than half of either track, nor more than what is left.
    fn crossfade_length(&self) -> u64 {
        let half = |deck: &Option<Deck<S>>| {
            deck.as_ref()
                .and_then(|deck| deck.source.length())
                .map_or(u64::MAX, |length| length / 2)
        };
        let left = self.current.as_ref().and_then(|deck| deck.source.remaining()).unwrap_or(0);
        self.crossfade.min(half(&self.current)).min(half(&self.next)).min(left)
    }

    /// Frames that can be rendered before anything changes: a join, the end of a fade…
    fn uniform_frames(&self) -> usize {
        let Some(current) = &self.current else { return 0 };
        let mut frames = current.source.available();
        if let Some(left) = self.frames_before_crossfade() {
            frames = frames.min(usize::try_from(left).unwrap_or(usize::MAX));
        }
        if let Some(leaving) = &self.leaving {
            let left = leaving.length - leaving.done;
            frames = frames.min(usize::try_from(left).unwrap_or(usize::MAX));
            // Both tracks wait for the one that is late, so that they stay aligned.
            if !leaving.is_silent() {
                frames = frames.min(leaving.deck.source.available());
            }
        }
        frames
    }

    fn render_uniform(&mut self, out: &mut [f32]) {
        let Some(current) = &mut self.current else { return };
        current.read(self.normalize, out);
        let Some(leaving) = &mut self.leaving else { return };

        self.scratch.clear();
        self.scratch.resize(out.len(), 0.0);
        if !leaving.is_silent() {
            leaving.deck.read(self.normalize, &mut self.scratch);
        }
        let (entering, _) = out.as_chunks_mut::<CHANNELS>();
        let (exiting, _) = self.scratch.as_chunks::<CHANNELS>();
        for (entering, exiting) in entering.iter_mut().zip(exiting) {
            // Sine and cosine: the squares always add up to one, and so does the loudness.
            let progress = (leaving.done as f32 + 0.5) / leaving.length as f32;
            let (rise, fall) = (progress * FRAC_PI_2).sin_cos();
            for (sample, exiting) in entering.iter_mut().zip(exiting) {
                *sample = *sample * rise + exiting * fall;
            }
            leaving.done += 1;
        }
        if leaving.done >= leaving.length {
            self.leaving = None;
        }
    }

    fn apply_effects(&mut self, samples: &mut [f32]) {
        self.equalizer.process(samples);
        if self.mono.is_settled() && self.mono.value() == 0.0 {
            return;
        }
        let (frames, _) = samples.as_chunks_mut::<CHANNELS>();
        for [left, right] in frames {
            let amount = self.mono.advance();
            let middle = f32::midpoint(*left, *right);
            *left += (middle - *left) * amount;
            *right += (middle - *right) * amount;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;
    use sillon_domain::EqPreset;

    use super::*;
    use crate::test_support::{left, max_difference, peak, rms, sine};

    const SECOND: usize = MIX_RATE as usize;

    /// A track already in memory, or loaded only up to `loaded` frames.
    #[derive(Debug)]
    struct Tape {
        samples: Vec<f32>,
        position: usize,
        loaded: usize,
        length_known: bool,
        /// Frames announced that do not exist: some files only tell an estimate.
        missing: usize,
        gain_db: Option<f32>,
    }

    fn tape(samples: impl Into<Vec<f32>>) -> Tape {
        let samples = samples.into();
        let loaded = samples.len() / 2;
        Tape { samples, position: 0, loaded, length_known: true, missing: 0, gain_db: None }
    }

    impl Tape {
        fn frames(&self) -> usize {
            self.samples.len() / 2
        }
    }

    impl Source for Tape {
        fn available(&self) -> usize {
            self.loaded - self.position
        }

        fn read(&mut self, out: &mut [f32]) {
            let start = self.position * 2;
            out.copy_from_slice(&self.samples[start..start + out.len()]);
            self.position += out.len() / 2;
        }

        fn is_over(&self) -> bool {
            self.position == self.frames()
        }

        fn remaining(&self) -> Option<u64> {
            self.length_known.then(|| (self.frames() + self.missing - self.position) as u64)
        }

        fn length(&self) -> Option<u64> {
            self.length_known.then(|| (self.frames() + self.missing) as u64)
        }

        fn normalization_db(&self) -> Option<f32> {
            self.gain_db
        }
    }

    fn settings(crossfade: Duration) -> AudioSettings {
        AudioSettings { crossfade, ..AudioSettings::default() }
    }

    fn mixer(crossfade: Duration, current: Tape, next: Option<Tape>) -> Mixer<Tape> {
        let mut mixer = Mixer::new(&settings(crossfade));
        mixer.play(current);
        mixer.set_next(next);
        mixer
    }

    /// Everything the mixer has to say, with the frame of the join.
    fn play_out(mixer: &mut Mixer<Tape>, block: usize) -> (Vec<f32>, Option<usize>) {
        let (mut all, mut joined) = (Vec::new(), None);
        let mut buffer = vec![0.0; block * 2];
        loop {
            let rendered = mixer.render(&mut buffer);
            if let Some(at) = rendered.joined_at {
                joined = Some(all.len() / 2 + at);
            }
            all.extend_from_slice(&buffer[..rendered.frames * 2]);
            if rendered.frames < block {
                return (all, joined);
            }
        }
    }

    #[test]
    fn a_gapless_join_of_two_halves_is_the_original() {
        let whole = sine(441.3, 0.5, SECOND);
        for cut in [1, 12_345, 22_050] {
            let (first, second) = whole.split_at(cut * 2);
            let mut mixer = mixer(Duration::ZERO, tape(first), Some(tape(second)));
            let (played, joined) = play_out(&mut mixer, 512);
            assert_eq!(joined, Some(cut));
            assert_eq!(played, whole, "cut at {cut}");
        }
    }

    #[test]
    fn a_crossfade_keeps_the_loudness_steady() {
        let first = sine(440.0, 0.4, 6 * SECOND);
        let second = sine(660.0, 0.4, 6 * SECOND);
        let mut mixer = mixer(Duration::from_secs(2), tape(first), Some(tape(second)));
        let (played, joined) = play_out(&mut mixer, 512);
        assert_eq!(joined, Some(4 * SECOND));
        assert_eq!(played.len() / 2, 10 * SECOND);
        let expected = 0.4 / std::f32::consts::SQRT_2;
        for (tenth, window) in played.chunks(SECOND / 10 * 2).enumerate() {
            let deviation = 20.0 * (rms(window) / expected).log10();
            assert!(deviation.abs() < 0.5, "{deviation} dB at {tenth} tenths");
        }
    }

    #[test]
    fn a_crossfade_starts_with_the_old_track_and_ends_with_the_new_one() {
        let mut mixer = mixer(
            Duration::from_secs(1),
            tape(vec![0.5; 4 * SECOND]),
            Some(tape(vec![-0.5; 4 * SECOND])),
        );
        let (played, _) = play_out(&mut mixer, 512);
        let played = left(&played);
        assert_eq!(played[SECOND - 1], 0.5);
        assert!((played[SECOND] - 0.5).abs() < 1e-3);
        assert!((played[2 * SECOND - 1] + 0.5).abs() < 1e-3);
        assert_eq!(played[2 * SECOND], -0.5);
    }

    #[test]
    fn a_crossfade_follows_an_equal_power_curve() {
        let left_only: Vec<f32> = [1.0, 0.0].repeat(2 * SECOND);
        let right_only: Vec<f32> = [0.0, 1.0].repeat(2 * SECOND);
        let mut mixer = mixer(Duration::from_secs(1), tape(left_only), Some(tape(right_only)));
        let (played, _) = play_out(&mut mixer, 512);
        let fade = &played[2 * SECOND..4 * SECOND];
        for (frame, sides) in fade.chunks(2).enumerate() {
            let angle = FRAC_PI_2 * frame as f32 / SECOND as f32;
            let expected = [angle.cos(), angle.sin()];
            assert!(max_difference(sides, &expected) < 1e-3, "{sides:?} at {frame}");
        }
    }

    #[test]
    fn a_track_shorter_than_announced_does_not_stall_the_crossfade() {
        let mut first = tape(sine(440.0, 0.4, 4 * SECOND));
        first.missing = SECOND;
        let second = tape(vec![0.5; 2 * 4 * SECOND]);
        let mut mixer = mixer(Duration::from_secs(2), first, Some(second));
        let (played, joined) = play_out(&mut mixer, 512);
        assert_eq!(joined, Some(3 * SECOND));
        assert_eq!(played.len() / 2, 7 * SECOND);
        assert_eq!(played.last(), Some(&0.5));
    }

    #[test]
    fn short_tracks_get_a_shorter_crossfade() {
        let long = || tape(sine(440.0, 0.4, 60 * SECOND));
        let short = || tape(sine(660.0, 0.4, 4 * SECOND));
        for (first, second) in [(long(), short()), (short(), long())] {
            let total = first.frames() + second.frames();
            let mut mixer = mixer(Duration::from_secs(12), first, Some(second));
            let (played, _) = play_out(&mut mixer, 4_096);
            assert_eq!(played.len() / 2, total - 2 * SECOND);
        }
    }

    #[test]
    fn a_crossfade_is_limited_to_twelve_seconds() {
        let long = || tape(sine(440.0, 0.4, 60 * SECOND));
        let mut mixer = mixer(Duration::from_mins(1), long(), Some(long()));
        let (played, _) = play_out(&mut mixer, 4_096);
        assert_eq!(played.len() / 2, 108 * SECOND);
    }

    #[test]
    fn a_late_next_track_is_faded_in_with_the_time_left() {
        let mut next = tape(vec![0.4; 2 * 10 * SECOND]);
        next.loaded = 0;
        let first = tape(sine(440.0, 0.4, 10 * SECOND));
        let mut mixer = mixer(Duration::from_secs(4), first, Some(next));
        let mut out = vec![0.0; 9 * SECOND * 2];
        assert_eq!(mixer.render(&mut out), Rendered { frames: 9 * SECOND, joined_at: None });
        mixer.sources_mut().last().unwrap().loaded = 10 * SECOND;
        let (rest, joined) = play_out(&mut mixer, 512);
        assert_eq!(joined, Some(0));
        assert_eq!(rest.len() / 2, 10 * SECOND);
        assert!(rest[0].abs() < 1e-3, "fades in");
        assert_eq!(rest[2 * SECOND..], vec![0.4; 2 * 9 * SECOND], "and is there in time");
    }

    #[test]
    fn a_next_track_that_is_not_ready_at_the_end_is_waited_for() {
        let mut next = tape(sine(660.0, 0.4, SECOND));
        next.loaded = 0;
        let mut mixer = mixer(Duration::ZERO, tape(sine(440.0, 0.4, 100)), Some(next));
        let mut out = [0.0; 1_024];
        assert_eq!(mixer.render(&mut out), Rendered { frames: 100, joined_at: None });
        assert!(mixer.current().unwrap().is_over());
        mixer.sources_mut().last().unwrap().loaded = SECOND;
        assert_eq!(mixer.render(&mut out), Rendered { frames: 512, joined_at: Some(0) });
    }

    #[test]
    fn a_track_of_unknown_length_is_joined_without_a_gap() {
        let whole = sine(440.0, 0.5, SECOND);
        let (first, second) = whole.split_at(20_000);
        let mut first = tape(first);
        first.length_known = false;
        let mut mixer = mixer(Duration::from_secs(5), first, Some(tape(second)));
        assert_eq!(play_out(&mut mixer, 512).0, whole);
    }

    #[test]
    fn a_stall_during_a_crossfade_loses_nothing() {
        let first = tape(sine(440.0, 0.4, 4 * SECOND));
        let second = || tape(sine(660.0, 0.4, 4 * SECOND));
        let mut smooth = mixer(Duration::from_secs(2), first, Some(second()));
        let expected = play_out(&mut smooth, 512).0;

        let mut late = second();
        late.loaded = 1_000;
        let first = tape(sine(440.0, 0.4, 4 * SECOND));
        let mut stalled = mixer(Duration::from_secs(2), first, Some(late));
        let mut played = play_out(&mut stalled, 512).0;
        assert_eq!(played.len() / 2, 2 * SECOND + 1_000);
        stalled.current_mut().unwrap().loaded = 4 * SECOND;
        played.extend(play_out(&mut stalled, 512).0);
        assert_eq!(played, expected);
    }

    #[test]
    fn normalization_applies_the_gain_of_each_track() {
        let track = |db| {
            let mut tape = tape(vec![0.5; 2_000]);
            tape.gain_db = Some(db);
            tape
        };
        let mut on = mixer(Duration::ZERO, track(-6.0206), Some(track(6.0206)));
        let played = play_out(&mut on, 300).0;
        assert!((played[0] - 0.25).abs() < 1e-4 && (played[1_999] - 0.25).abs() < 1e-4);
        assert!((played[2_000] - 1.0).abs() < 1e-4);

        let mut off = Mixer::new(&AudioSettings { normalize: false, ..Default::default() });
        off.play(track(-6.0));
        assert_eq!(play_out(&mut off, 300).0, vec![0.5; 2_000]);
    }

    #[test]
    fn switching_normalization_makes_no_click() {
        let mut track = tape(vec![0.5; 2 * SECOND]);
        track.gain_db = Some(-12.0);
        let mut mixer = mixer(Duration::ZERO, track, None);
        let mut out = vec![0.0; SECOND];
        mixer.render(&mut out[..1_000]);
        mixer.configure(&AudioSettings { normalize: false, ..Default::default() });
        mixer.render(&mut out[1_000..]);
        let heard = left(&out);
        let steepest = heard.windows(2).fold(0.0_f32, |max, w| max.max((w[1] - w[0]).abs()));
        assert!(steepest < 0.001, "{steepest}");
        assert_eq!(heard.last(), Some(&0.5));
    }

    #[test]
    fn mono_plays_the_average_on_both_sides_and_switches_without_a_click() {
        let one_sided: Vec<f32> = [0.8, 0.0].repeat(SECOND);
        let mut mixer = mixer(Duration::ZERO, tape(one_sided), None);
        let mut out = vec![0.0; SECOND];
        mixer.render(&mut out[..1_000]);
        assert_eq!(out[..2], [0.8, 0.0]);
        mixer.configure(&AudioSettings { mono: true, ..Default::default() });
        mixer.render(&mut out);
        let steepest = left(&out).windows(2).fold(0.0_f32, |max, w| max.max((w[1] - w[0]).abs()));
        assert!(steepest < 0.001, "{steepest}");
        assert!((out[SECOND - 2] - 0.4).abs() < 1e-6 && (out[SECOND - 1] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn the_equalizer_is_applied_to_the_mix() {
        let tone = sine(63.0, 0.2, 2 * SECOND);
        let mut mixer =
            Mixer::new(&AudioSettings { equalizer: EqPreset::Bass.curve(), ..Default::default() });
        mixer.play(tape(tone));
        let played = play_out(&mut mixer, 512).0;
        let gain = 20.0 * (peak(&played[2 * SECOND..]) / 0.2).log10();
        assert!((gain - 6.0).abs() < 1.0, "{gain} dB");
    }

    #[test]
    fn nothing_echoes_after_a_cut() {
        let mut samples = sine(63.0, 0.5, 4_096);
        samples.extend(vec![0.0; 2 * 4_096]);
        let mut mixer =
            Mixer::new(&AudioSettings { equalizer: EqPreset::Bass.curve(), ..Default::default() });
        mixer.play(tape(samples));
        let mut out = vec![0.0; 2 * 4_096];
        mixer.render(&mut out);
        mixer.cut();
        mixer.render(&mut out);
        assert_eq!(out, vec![0.0; 2 * 4_096]);
    }

    #[test]
    fn playing_another_track_forgets_everything_else() {
        let mut mixer = mixer(Duration::ZERO, tape(vec![0.5; 200]), Some(tape(vec![0.6; 200])));
        mixer.play(tape(vec![0.1; 200]));
        assert_eq!(play_out(&mut mixer, 512), (vec![0.1; 200], None));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        #[test]
        fn the_size_of_the_blocks_does_not_change_the_audio(
            block in 1_usize..3_000,
            first in 1_usize..8_000,
            second in 1_usize..8_000,
            crossfade_ms in 0_u64..100,
        ) {
            let play = |block| {
                let mut mixer = mixer(
                    Duration::from_millis(crossfade_ms),
                    tape(sine(440.0, 0.5, first)),
                    Some(tape(sine(550.0, 0.5, second))),
                );
                play_out(&mut mixer, block)
            };
            let (reference, joined) = play(100_000);
            let fade = (first + second) - reference.len() / 2;
            prop_assert!(fade <= first.min(second) / 2);
            prop_assert_eq!(joined, Some(first - fade));
            let (played, joined_again) = play(block);
            prop_assert_eq!(joined_again, joined);
            prop_assert!(max_difference(&played, &reference) < 1e-6);
        }
    }
}
