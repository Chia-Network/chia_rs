use crate::Signature;
use chia_traits::Streamable;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use std::fmt;

impl Serialize for Signature {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let bytes = self.to_bytes().map_err(ser::Error::custom)?;
        chia_serde::ser_bytes(&bytes, serializer, true)
    }
}

impl<'de> Deserialize<'de> for Signature {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SignatureVisitor;

        impl de::Visitor<'_> for SignatureVisitor {
            type Value = Signature;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a version-tagged SHRINCS signature as bytes or hex")
            }

            fn visit_bytes<E: de::Error>(self, bytes: &[u8]) -> Result<Signature, E> {
                Signature::from_bytes(bytes).map_err(E::custom)
            }

            fn visit_str<E: de::Error>(self, hex: &str) -> Result<Signature, E> {
                Signature::from_hex(hex).map_err(E::custom)
            }
        }

        if deserializer.is_human_readable() {
            deserializer.deserialize_any(SignatureVisitor)
        } else {
            deserializer.deserialize_bytes(SignatureVisitor)
        }
    }
}
