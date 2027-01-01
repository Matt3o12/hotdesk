use std::fmt;

use serde::{Deserialize, Deserializer, de::Visitor};

/// Whether a VM gives memory back to the host while it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReturnMemory {
    /// If it costs hardly anything on this host
    Auto,
    Always,
    Never,
}

/// As in a file, without quotes
impl fmt::Display for ReturnMemory {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(match self {
            Self::Auto => "auto",
            Self::Always => "true",
            Self::Never => "false",
        })
    }
}

impl<'de> Deserialize<'de> for ReturnMemory {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Value;
        impl Visitor<'_> for Value {
            type Value = ReturnMemory;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("\"auto\", true or false")
            }

            fn visit_bool<E>(self, value: bool) -> Result<ReturnMemory, E> {
                Ok(if value {
                    ReturnMemory::Always
                } else {
                    ReturnMemory::Never
                })
            }

            fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<ReturnMemory, E> {
                if text == "auto" {
                    Ok(ReturnMemory::Auto)
                } else {
                    Err(E::invalid_value(serde::de::Unexpected::Str(text), &self))
                }
            }
        }
        deserializer.deserialize_any(Value)
    }
}
