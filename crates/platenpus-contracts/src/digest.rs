use serde::{Deserialize, Serialize};

use crate::ContractError;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256Digest(String);

impl Sha256Digest {
    pub fn parse(value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        let hex = value
            .strip_prefix("sha256:")
            .ok_or(ContractError::InvalidSha256)?;
        if hex.len() != 64
            || !hex
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(ContractError::InvalidSha256);
        }
        Ok(Self(value))
    }

    pub fn from_hex(hex: &str) -> Result<Self, ContractError> {
        Self::parse(format!("sha256:{hex}"))
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(format!(
            "sha256:{}",
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        ))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn hex(&self) -> &str {
        self.0.strip_prefix("sha256:").unwrap_or(&self.0)
    }
}

impl std::fmt::Display for Sha256Digest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for Sha256Digest {
    type Error = ContractError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl std::str::FromStr for Sha256Digest {
    type Err = ContractError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl From<Sha256Digest> for String {
    fn from(value: Sha256Digest) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_lowercase_sha256() {
        let text = format!("sha256:{}", "a".repeat(64));
        assert!(Sha256Digest::parse(text.clone()).is_ok());
        assert_eq!(Sha256Digest::parse(text).map(|d| d.hex().len()), Ok(64));
    }

    #[test]
    fn rejects_bad_digests() {
        for bad in [
            "sha256:".to_owned(),
            format!("sha256:{}", "A".repeat(64)),
            format!("sha256:{}", "g".repeat(64)),
            format!("sha256:{}", "a".repeat(63)),
            "md5:abc".to_owned(),
        ] {
            assert_eq!(Sha256Digest::parse(bad), Err(ContractError::InvalidSha256));
        }
    }
}
