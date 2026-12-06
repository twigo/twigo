//! The text of Twigo's ids and digests: two lowercase hexadecimal digits a
//! byte.

use std::fmt;

/// Text that is not the lowercase hexadecimal digits of an id or a digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotHex(usize);

impl fmt::Display for NotHex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not {} lowercase hexadecimal digits", self.0)
    }
}

impl std::error::Error for NotHex {}

/// The digits of `bytes`, as [`hex_text!`](crate::hex_text) writes them.
pub fn encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The bytes of `text`, as [`hex_text!`](crate::hex_text) reads them.
pub fn decode<const N: usize>(text: &str) -> Result<[u8; N], NotHex> {
    let digits = text.as_bytes();
    let wrong = NotHex(2 * N);
    if digits.len() != 2 * N {
        return Err(wrong);
    }
    let mut bytes = [0; N];
    for (byte, [high, low]) in bytes.iter_mut().zip(digits.as_chunks::<2>().0) {
        let (high, low) = nibble(*high).zip(nibble(*low)).ok_or(wrong)?;
        *byte = high << 4 | low;
    }
    Ok(bytes)
}

/// Writes the type `$name`, a tuple of one byte array, as its hexadecimal
/// digits and reads it back from them alone, in text, in `Debug` and in serde.
#[macro_export]
macro_rules! hex_text {
    ($name:ident) => {
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&$crate::hex::encode(&self.0))
            }
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self)
            }
        }

        impl std::str::FromStr for $name {
            type Err = $crate::hex::NotHex;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                $crate::hex::decode(text).map(Self)
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = <String as serde::Deserialize>::deserialize(deserializer)?;
                text.parse().map_err(serde::de::Error::custom)
            }
        }
    };
}

fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::DraftId;

    #[test]
    fn an_id_reads_back_from_its_text_and_from_no_other() {
        let text = "0123456789abcdef0011223344556677";
        let id: DraftId = text.parse().unwrap();
        assert_eq!(id.to_string(), text);
        assert_eq!(serde_json::to_value(id).unwrap(), json!(text));
        for other in [
            "0123456789ABCDEF0011223344556677",
            "0123456789abcdef001122334455667",
            "0123456789abcdef00112233445566778",
            "0123456789abcdef001122334455667g",
            "+123456789abcdef0011223344556677",
            "",
        ] {
            assert!(other.parse::<DraftId>().is_err(), "{other}");
            assert!(
                serde_json::from_value::<DraftId>(json!(other)).is_err(),
                "{other}"
            );
        }
    }
}
