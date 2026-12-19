use openidea_plugin::{Error, host};
use serde::Serialize;

#[derive(Clone, Copy, Serialize, Debug, PartialEq)]
#[serde(rename_all = "PascalCase")]
pub struct Rates {
    pub memory: i32,
    pub block: i32,
    pub mutex: i32,
}

impl Rates {
    pub fn read() -> Result<Self, Error> {
        fn rate(key: &str, fallback: i32) -> Result<i32, Error> {
            let value = host::setting_number(key).unwrap_or(fallback.into());
            if !(1.0..=i32::MAX as f64).contains(&value) || value.fract() != 0. {
                return Err(format!(
                    "Set {key} to an integer between 1 and 2147483647 in Go Profiler settings."
                )
                .into());
            }
            Ok(value as i32)
        }
        Ok(Self {
            memory: rate("memoryRate", 524288)?,
            block: rate("blockRate", 10000)?,
            mutex: rate("mutexFraction", 10)?,
        })
    }

    pub fn flag(self, kind: &str) -> Option<String> {
        match kind {
            "heap" => Some(format!("-memprofilerate={}", self.memory)),
            "block" => Some(format!("-blockprofilerate={}", self.block)),
            "mutex" => Some(format!("-mutexprofilefraction={}", self.mutex)),
            _ => None,
        }
    }
}
