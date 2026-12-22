use std::time::Duration;

use sillon_application::ports::MediaCommand;

/// Decodes a command sent by Kotlin. The codes mirror `enum class Command` in `NativeBridge.kt`.
pub fn decode(code: i32, value: i64) -> Option<MediaCommand> {
    Some(match code {
        0 => MediaCommand::Play,
        1 => MediaCommand::Pause,
        2 => MediaCommand::TogglePlay,
        3 => MediaCommand::Next,
        4 => MediaCommand::Previous,
        5 => MediaCommand::Stop,
        6 => MediaCommand::SeekTo(Duration::from_millis(u64::try_from(value).unwrap_or(0))),
        7 => MediaCommand::ToggleLike,
        8 => MediaCommand::FocusLostTransient,
        9 => MediaCommand::FocusLost,
        10 => MediaCommand::FocusGained,
        11 => MediaCommand::BecomingNoisy,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the Kotlin source, so that the two lists cannot drift apart.
    #[test]
    fn every_kotlin_command_decodes_to_the_command_of_the_same_name() {
        let source =
            include_str!("../../../android/app/src/main/java/app/sillon/player/NativeBridge.kt");
        let commands: Vec<(String, i32)> = source
            .lines()
            .filter_map(|line| line.trim().strip_suffix("),")?.split_once('('))
            .filter_map(|(name, code)| Some((name.replace('_', ""), code.parse().ok()?)))
            .collect();

        assert_eq!(commands.len(), 12);
        for (name, code) in commands {
            let decoded = format!("{:?}", decode(code, 0).expect("a known code"));
            let decoded = decoded.split('(').next().unwrap_or_default().to_uppercase();
            assert_eq!(decoded, name, "code {code}");
        }
    }

    #[test]
    fn seek_carries_its_position_and_never_goes_before_the_start() {
        assert_eq!(decode(6, 61_500), Some(MediaCommand::SeekTo(Duration::from_millis(61_500))));
        assert_eq!(decode(6, -5), Some(MediaCommand::SeekTo(Duration::ZERO)));
    }

    #[test]
    fn an_unknown_code_is_ignored() {
        assert_eq!(decode(99, 0), None);
    }
}
