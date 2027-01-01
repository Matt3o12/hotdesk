use std::fmt;

use serde::{Deserialize, Deserializer, de::Visitor};

/// What the user has chosen to start if no profile is named, as in a file
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DefaultProfile {
    Named(String),
    Nothing,
}

impl<'de> Deserialize<'de> for DefaultProfile {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Value;
        impl Visitor<'_> for Value {
            type Value = DefaultProfile;

            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("the name of a profile or false")
            }

            fn visit_bool<E: serde::de::Error>(self, value: bool) -> Result<DefaultProfile, E> {
                if value {
                    return Err(E::invalid_value(serde::de::Unexpected::Bool(true), &self));
                }
                Ok(DefaultProfile::Nothing)
            }

            fn visit_str<E>(self, name: &str) -> Result<DefaultProfile, E> {
                Ok(DefaultProfile::Named(name.to_owned()))
            }
        }
        deserializer.deserialize_any(Value)
    }
}
