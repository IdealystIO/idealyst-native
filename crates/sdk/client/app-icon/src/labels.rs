//! The words the platform gives for a badge.

use std::sync::{Arc, RwLock};

/// The words a badge carries where a platform draws or reads it out itself:
/// Windows draws the count into the taskbar overlay and reads the description
/// to screen readers. English until the app installs its own with
/// [`install_app_icon_labels`].
#[derive(Clone)]
pub struct AppIconLabels {
    /// The text drawn for a count: "7", "99+".
    pub count_text: Arc<dyn Fn(u32) -> String + Send + Sync>,
    /// What a screen reader says for a count badge.
    pub count_description: Arc<dyn Fn(u32) -> String + Send + Sync>,
    /// What a screen reader says for a dot badge.
    pub dot_description: String,
}

impl AppIconLabels {
    /// The English words.
    pub fn english() -> Self {
        Self {
            count_text: Arc::new(|n| if n > 99 { "99+".into() } else { n.to_string() }),
            count_description: Arc::new(|n| format!("{n} new")),
            dot_description: "New activity".into(),
        }
    }
}

impl Default for AppIconLabels {
    fn default() -> Self {
        Self::english()
    }
}

impl std::fmt::Debug for AppIconLabels {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppIconLabels").field("dot_description", &self.dot_description).finish_non_exhaustive()
    }
}

static INSTALLED: RwLock<Option<Arc<AppIconLabels>>> = RwLock::new(None);

/// Make `labels` the words used from the next badge change.
pub fn install_app_icon_labels(labels: AppIconLabels) {
    *INSTALLED.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(labels));
}

/// The installed words, or [`AppIconLabels::english`].
pub fn app_icon_labels() -> Arc<AppIconLabels> {
    INSTALLED.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_else(|| Arc::new(AppIconLabels::english()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_counts_stop_at_99_plus() {
        let l = AppIconLabels::english();
        assert_eq!((l.count_text)(7), "7");
        assert_eq!((l.count_text)(99), "99");
        assert_eq!((l.count_text)(100), "99+");
        assert_eq!((l.count_description)(3), "3 new");
    }
}
