use std::fmt;

use serde::{
    Deserializer, Serializer,
    de::{self, Visitor},
};

pub fn ser_bytes<S>(value: &[u8], serializer: S, include_0x: bool) -> Result<S::Ok, S::Error>
where
    S: Serializer,
{
    if serializer.is_human_readable() {
        if include_0x {
            serializer.serialize_str(&format!("0x{}", hex::encode(value)))
        } else {
            serializer.serialize_str(&hex::encode(value))
        }
    } else {
        serializer.serialize_bytes(value)
    }
}

pub fn de_bytes<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<Vec<u8>>,
{
    de_bytes_with_limit::<D, T, { usize::MAX }>(deserializer)
}

/// Decode the same byte representation as `de_bytes`, checking its length before
/// copying borrowed bytes or decoding hex.
pub fn de_bytes_with_limit<'de, D, T, const MAX: usize>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<Vec<u8>>,
{
    struct BytesVisitor<const MAX: usize>;

    impl<const MAX: usize> BytesVisitor<MAX> {
        fn check_size<E: de::Error>(len: usize) -> Result<(), E> {
            if len > MAX {
                return Err(E::custom("sequence too large"));
            }
            Ok(())
        }
    }

    impl<const MAX: usize> Visitor<'_> for BytesVisitor<MAX> {
        type Value = Vec<u8>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a byte buffer or hex string with an optional 0x prefix")
        }

        fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Self::Value, E> {
            Self::check_size(bytes.len())?;
            Ok(bytes.to_vec())
        }

        fn visit_byte_buf<E: de::Error>(self, bytes: Vec<u8>) -> Result<Self::Value, E> {
            Self::check_size(bytes.len())?;
            Ok(bytes)
        }

        fn visit_str<E: de::Error>(self, hex: &str) -> Result<Self::Value, E> {
            let hex = hex
                .strip_prefix("0x")
                .or_else(|| hex.strip_prefix("0X"))
                .unwrap_or(hex);
            Self::check_size(hex.len().div_ceil(2))?;
            hex::decode(hex).map_err(E::custom)
        }
    }

    let bytes = if deserializer.is_human_readable() {
        deserializer.deserialize_any(BytesVisitor::<MAX>)?
    } else {
        deserializer.deserialize_bytes(BytesVisitor::<MAX>)?
    };
    let length = bytes.len();
    bytes.try_into().map_err(|_: T::Error| {
        de::Error::custom(format_args!(
            "Can't convert a byte buffer of length {length} to the output type."
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use anyhow::Result;

    #[test]
    fn test_encode_hex() -> Result<()> {
        let original = b"hello";

        let mut ser = serde_json::Serializer::new(Vec::new());
        ser_bytes(original, &mut ser, false)?;
        let result = String::from_utf8(ser.into_inner())?;
        assert_eq!(result, "\"68656c6c6f\"");

        let mut de = serde_json::Deserializer::from_str(&result);
        let bytes = de_bytes::<_, Vec<u8>>(&mut de)?;
        assert_eq!(bytes, original);

        Ok(())
    }

    #[test]
    fn test_encode_0x() -> Result<()> {
        let original = b"hello";

        let mut ser = serde_json::Serializer::new(Vec::new());
        ser_bytes(original, &mut ser, true)?;
        let result = String::from_utf8(ser.into_inner())?;
        assert_eq!(result, "\"0x68656c6c6f\"");

        let mut de = serde_json::Deserializer::from_str(&result);
        let bytes = de_bytes::<_, Vec<u8>>(&mut de)?;
        assert_eq!(bytes, original);

        Ok(())
    }

    #[test]
    fn test_encode_binary() -> Result<()> {
        let original = b"hello";

        let mut output = Vec::new();
        let mut ser = bincode::Serializer::new(&mut output, bincode::options());
        ser_bytes(original, &mut ser, true)?;
        assert_eq!(hex::encode(&output), "0568656c6c6f");

        let mut de = bincode::Deserializer::from_slice(&output, bincode::options());
        let bytes = de_bytes::<_, Vec<u8>>(&mut de)?;
        assert_eq!(bytes, original);

        let mut de = bincode::Deserializer::from_slice(&output, bincode::options());
        assert_eq!(de_bytes_with_limit::<_, Vec<u8>, 5>(&mut de)?, original);
        let mut de = bincode::Deserializer::from_slice(&output, bincode::options());
        assert!(de_bytes_with_limit::<_, Vec<u8>, 4>(&mut de).is_err());

        Ok(())
    }
}
