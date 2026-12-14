//! What the web and GPU twins share: the signed plugin bundle, the sandbox it
//! runs in, the tree that mounts it, and how a mounted tree is written down
//! to compare (`tests/web.rs`, `tests/gpu.rs`, golden `tests/panel.tree`).
//!
//! The bundle is `spike-plugin` (stream-spike's `PLUGIN_WASM`), signed here
//! with a fixed key. Ed25519 signing is deterministic, so both twins mount
//! the same bytes: [`signed_plugin`]'s output is the one file a plugin
//! author would ship.

use remote_bundle::{sign, with_metadata, Metadata, PublicKey, SigningKey};
use remote_host::remote::{ComponentSet, RemoteApp, Sandbox, Trust};
use runtime_core::{ui, Element};
use runtime_vocabulary::robot::TreeNode;
use spike_points::{Accent, Panel, PanelProps};

/// The plugin's name in the app.
pub const PLUGIN: &str = "acme.panel";

/// A test key. Never a real one: anyone reading this can sign with it.
const KEY_HEX: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";

fn key() -> SigningKey {
    SigningKey::from_hex(KEY_HEX).expect("a 64-character hex key")
}

/// The author's public key, as an app pins it at install.
pub fn author() -> PublicKey {
    key().public()
}

/// The plugin as its author ships it: release metadata and a signature.
pub fn signed_plugin() -> Vec<u8> {
    let meta = Metadata { name: "panel".into(), package: "spike-plugin".into(), version: "0.1.0".into(), codec: 2 };
    sign(&with_metadata(stream_spike::PLUGIN_WASM, &meta).expect("metadata"), &key()).expect("signs")
}

/// What the app lets the plugin reach: the `Panel` point, idea-ui's
/// components, the `Accent` context, and only bundles its author signed.
pub fn sandbox() -> Sandbox {
    Sandbox::new()
        .points([Panel::def()])
        .components(ComponentSet::crates(["idea_ui"]))
        .contexts(ComponentSet::paths(["spike_points::Accent"]))
        .trust(Trust::default().key(author()).require_signature())
}

/// The app's tree: idea-ui's theme and the `Accent` context provided, and
/// the plugin's `card` implementation of `Panel` mounted inside.
pub fn app(plugins: &RemoteApp) -> Element {
    idea_ui::install_idea_theme(idea_ui::light_theme());
    runtime_world::provide(Accent { name: "teal".into() });
    let panel = plugins.mount::<Panel>(PLUGIN, "card", PanelProps { title: "Pull requests".into() });
    ui! {
        view(test_id = "host") {
            panel
        }
    }
}

/// The mounted tree as text, one element per line, indented by depth: each
/// element's kind, role, test id and label. Element ids are left out (they count
/// registrations, which differ by backend), and so are frames: this
/// compares what was mounted, not how each backend measured it.
pub fn tree_text(roots: &[TreeNode]) -> String {
    fn walk(node: &TreeNode, depth: usize, out: &mut String) {
        out.push_str(&"  ".repeat(depth));
        out.push_str(&format!("{:?}", node.kind));
        if let Some(role) = &node.role {
            out.push_str(&format!(" role={role:?}"));
        }
        if let Some(id) = node.test_id {
            out.push_str(&format!(" #{id}"));
        }
        if let Some(label) = &node.label {
            out.push_str(&format!(" {label:?}"));
        }
        out.push('\n');
        for child in &node.children {
            walk(child, depth + 1, out);
        }
    }
    let mut out = String::new();
    for root in roots {
        walk(root, 0, &mut out);
    }
    out
}

/// The tree both twins must mount (`tests/panel.tree`).
pub const GOLDEN: &str = include_str!("../tests/panel.tree");
