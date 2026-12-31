use gpui_kit::{
    component::{Theme, ThemeMode},
    gpui::*,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ThemePreference {
    System,
    Light,
    #[default]
    Dark,
}

#[derive(Default)]
pub(crate) struct Appearance(pub ThemePreference);
impl Global for Appearance {}

impl ThemePreference {
    pub fn current(cx: &App) -> Self {
        cx.try_global::<Appearance>()
            .map_or(Self::default(), |a| a.0)
    }

    pub fn value(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn from_value(value: &str) -> Self {
        match value {
            "system" => Self::System,
            "light" => Self::Light,
            _ => Self::Dark,
        }
    }

    pub fn apply(self, cx: &mut App) {
        let mode = match self {
            Self::System => ThemeMode::from(cx.window_appearance()),
            Self::Light => ThemeMode::Light,
            Self::Dark => ThemeMode::Dark,
        };
        Theme::change(mode, None, cx);
        cx.set_global(Appearance(self));
    }

    pub fn load(dir: &Path) -> Self {
        std::fs::read(dir.join("appearance.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(self, dir: &Path, cx: &mut App) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let bytes = serde_json::to_vec(&self).map_err(std::io::Error::other)?;
        let tmp = dir.join("appearance.json.tmp");
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(tmp, dir.join("appearance.json"))?;
        self.apply(cx);
        Ok(())
    }
}

#[cfg(test)]
mod ui_tests {
    use super::ThemePreference;
    use gpui_kit::{TestAppContext, component::ActiveTheme as _};

    #[gpui_kit::test]
    fn theme_changes_and_is_restored(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(gpui_kit::init);
        cx.update(|cx| {
            ThemePreference::Light.save(dir.path(), cx).unwrap();
            assert!(!cx.theme().is_dark());
            assert_eq!(ThemePreference::current(cx), ThemePreference::Light);
            ThemePreference::Dark.apply(cx);
            assert!(cx.theme().is_dark());
            ThemePreference::load(dir.path()).apply(cx);
            assert!(!cx.theme().is_dark());
        });
    }
}
