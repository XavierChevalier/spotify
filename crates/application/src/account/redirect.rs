use zeroize::Zeroizing;

use crate::ports::Secret;

/// The address the browser came back to, once read.
pub(super) struct Redirect {
    pub state: Secret,
    pub answer: Answer,
}

pub(super) enum Answer {
    Code(Secret),
    /// OAuth error code, such as `access_denied`.
    Refused(String),
}

impl Redirect {
    /// `None` when the address is not the end of an authorization.
    pub fn parse(url: &Secret) -> Option<Self> {
        let (_, query) = url.expose().split_once('?')?;
        let query = query.split('#').next()?;
        let value = |name: &str| {
            let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
            decode(pairs.find(|(key, _)| *key == name)?.1)
        };
        let answer = match value("error") {
            Some(error) => Answer::Refused(error.expose().to_owned()),
            None => Answer::Code(value("code")?),
        };
        Some(Self { state: value("state")?, answer })
    }
}

/// Undoes percent-encoding. `None` when it is malformed.
fn decode(text: &str) -> Option<Secret> {
    let mut bytes = Zeroizing::new(Vec::with_capacity(text.len()));
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        bytes.push(match byte {
            b'%' => {
                let mut digit = || char::from(rest.next()?).to_digit(16);
                (digit()? * 16 + digit()?) as u8
            }
            b'+' => b' ',
            other => other,
        });
    }
    std::str::from_utf8(&bytes).ok().map(Secret::new)
}

/// Compares without revealing, through the time it takes, how much of `guess` is right.
pub(super) fn same_secret(expected: &Secret, guess: &Secret) -> bool {
    let (expected, guess) = (expected.expose().as_bytes(), guess.expose().as_bytes());
    let difference =
        expected.iter().zip(guess).fold(0, |all, (a, b)| all | std::hint::black_box(a ^ b));
    expected.len() == guess.len() && std::hint::black_box(difference) == 0
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn percent_encoding_is_undone_or_refused() {
        for (text, expected) in [
            ("abc-_.~", Some("abc-_.~")),
            ("a%2Fb%3d+c", Some("a/b= c")),
            ("%C3%A9", Some("é")),
            ("%C3", None),
            ("%4", None),
            ("%zz", None),
            ("%+1", None),
        ] {
            assert_eq!(
                decode(text).map(|it| it.expose().to_owned()).as_deref(),
                expected,
                "{text}"
            );
        }
    }

    proptest! {
        #[test]
        fn only_equal_secrets_are_the_same(a in "[ab]{0,4}", b in "[ab]{0,4}") {
            prop_assert_eq!(same_secret(&Secret::new(a.clone()), &Secret::new(b.clone())), a == b);
        }

        #[test]
        fn any_address_can_be_read_without_harm(url in ".{0,60}") {
            let _ = Redirect::parse(&Secret::new(url));
        }
    }
}
