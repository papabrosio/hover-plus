//! Appearance choices shared by all four local windows.
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
    /// True-black backgrounds for OLED panels; resolved in the front end
    /// independently of the operating system's light/dark setting.
    Oled,
}

pub fn appearance(theme: Theme) -> serde_json::Value {
    serde_json::json!({"theme": theme})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn themes_round_trip_through_serde() {
        for (theme, wire) in [
            (Theme::System, "\"system\""),
            (Theme::Light, "\"light\""),
            (Theme::Dark, "\"dark\""),
            (Theme::Oled, "\"oled\""),
        ] {
            assert_eq!(serde_json::to_string(&theme).unwrap(), wire);
            assert_eq!(serde_json::from_str::<Theme>(wire).unwrap(), theme);
        }
    }

    #[test]
    fn saved_preferences_still_parse_and_default_is_system() {
        // Preferences written before OLED existed keep their meaning.
        assert_eq!(
            serde_json::from_str::<Theme>("\"dark\"").unwrap(),
            Theme::Dark
        );
        assert_eq!(Theme::default(), Theme::System);
        assert_eq!(
            appearance(Theme::Oled),
            serde_json::json!({"theme": "oled"})
        );
    }
}
