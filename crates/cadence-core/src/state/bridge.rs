use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Eq, PartialEq, Default)]
pub struct BridgeSettings {
    pub url: String,
    pub token: String,
}

impl BridgeSettings {
    pub fn is_configured(&self) -> bool {
        !self.url.trim().is_empty() && !self.token.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(url: &str, token: &str) -> BridgeSettings {
        BridgeSettings {
            url: url.to_string(),
            token: token.to_string(),
        }
    }

    #[test]
    fn needs_both_url_and_token() {
        assert!(!BridgeSettings::default().is_configured());
        assert!(!settings("https://bridge.example", "").is_configured());
        assert!(!settings("", "pb_token").is_configured());
        assert!(!settings("  ", "pb_token").is_configured());
        assert!(!settings("https://bridge.example", " \n").is_configured());
        assert!(settings("https://bridge.example", "pb_token").is_configured());
    }
}
