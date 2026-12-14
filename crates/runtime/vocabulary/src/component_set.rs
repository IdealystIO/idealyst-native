//! [`ComponentSet`]: which components (or context types) something may
//! reach, by crate or path. What a plugin sandbox's allowlists are
//! (`remote::sandbox`, re-exported there) and what a live design palette
//! limits its vocabulary to; built in every build, since a palette needs no
//! `remote`.

/// A set of names by path: `module_path::Name` for components,
/// `module_path::Type` for contexts. Built from crate names (every path in
/// the crate) or path prefixes. What a sandbox's component and context
/// allowlists are, and what a live design palette allows.
///
/// The default is [`none`](Self::none): a set nobody filled in allows
/// nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentSet {
    /// `None`: every name.
    prefixes: Option<Vec<String>>,
}

impl Default for ComponentSet {
    fn default() -> ComponentSet {
        ComponentSet::none()
    }
}

impl ComponentSet {
    /// No names.
    pub fn none() -> ComponentSet {
        ComponentSet { prefixes: Some(Vec::new()) }
    }

    /// Every name: what an unsandboxed bundle reaches.
    pub fn all() -> ComponentSet {
        ComponentSet { prefixes: None }
    }

    /// Every name in these crates, by crate name as Rust spells it in a
    /// path (`idea_ui`, not `idea-ui`).
    pub fn crates<S: Into<String>>(crates: impl IntoIterator<Item = S>) -> ComponentSet {
        ComponentSet { prefixes: Some(crates.into_iter().map(Into::into).collect()) }
    }

    /// These names, and everything under them: `idea_ui::components::card`
    /// takes that module, `idea_ui::components::card::Card` that component.
    pub fn paths<S: Into<String>>(paths: impl IntoIterator<Item = S>) -> ComponentSet {
        ComponentSet::crates(paths)
    }

    /// This set with `other`'s names too.
    pub fn and(self, other: ComponentSet) -> ComponentSet {
        match (self.prefixes, other.prefixes) {
            (Some(mut a), Some(b)) => {
                a.extend(b);
                ComponentSet { prefixes: Some(a) }
            }
            _ => ComponentSet::all(),
        }
    }

    /// Whether `path` is in the set: equal to one of its prefixes, or under
    /// one at a `::` boundary (`idea_ui` takes `idea_ui::Card`, never
    /// `idea_ui_layout::Shell`).
    pub fn contains(&self, path: &str) -> bool {
        let Some(prefixes) = &self.prefixes else { return true };
        prefixes.iter().any(|p| path == p || path.strip_prefix(p.as_str()).is_some_and(|rest| rest.starts_with("::")))
    }

    /// Whether the set takes every name.
    pub fn is_all(&self) -> bool {
        self.prefixes.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crate_takes_its_own_paths_only() {
        let set = ComponentSet::crates(["idea_ui"]);
        assert!(set.contains("idea_ui::components::card::Card"));
        assert!(set.contains("idea_ui"));
        assert!(!set.contains("idea_ui_layout::Shell"), "a crate whose name starts the same");
        assert!(!set.contains("app::Checkout"));
        assert!(!ComponentSet::none().contains("idea_ui::Card"));
        assert!(ComponentSet::all().contains("anything::At::All"));
        assert!(!ComponentSet::default().contains("idea_ui::Card"), "the default allows nothing");
    }

    #[test]
    fn paths_take_a_module_or_one_component() {
        let set = ComponentSet::paths(["idea_ui::components::card::Card", "idea_ui::components::badge"]);
        assert!(set.contains("idea_ui::components::card::Card"));
        assert!(!set.contains("idea_ui::components::card::CardHeader"));
        assert!(set.contains("idea_ui::components::badge::Badge"));
        assert!(!set.contains("idea_ui::components::modal::Modal"));
        let both = ComponentSet::crates(["a"]).and(ComponentSet::crates(["b"]));
        assert!(both.contains("a::X") && both.contains("b::Y") && !both.contains("c::Z"));
        assert!(ComponentSet::none().and(ComponentSet::all()).is_all());
    }
}
