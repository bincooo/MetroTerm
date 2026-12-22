//! Shared panel contract types for MetroTerm.
//!
//! This crate is intentionally free of GPUI dependencies so panel crates and
//! the application can share panel identity, metadata and state snapshots
//! without pulling in the UI runtime.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use term_theme::ColorRgba;

/// Fragment key for in-memory per-workspace panel state.
pub const PANEL_STATE_WORKSPACE: &str = "workspace";
/// Fragment key for the per-workspace subset written to disk.
pub const PANEL_STATE_PERSISTED: &str = "persisted";
/// Fragment key for global panel settings.
pub const PANEL_STATE_SETTINGS: &str = "settings";

/// State exchanged through the panel contract.
///
/// Serialized as a JSON object with optional `workspace`, `persisted` and
/// `settings` fragments. `PanelState::default()` (a JSON `null`) means "no
/// fragments" and is used to reset workspace-scoped panel state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PanelState(pub Value);

impl PanelState {
    /// Fragment key for in-memory per-workspace panel state.
    pub const WORKSPACE: &'static str = PANEL_STATE_WORKSPACE;
    /// Fragment key for the per-workspace subset written to disk.
    pub const PERSISTED: &'static str = PANEL_STATE_PERSISTED;
    /// Fragment key for global panel settings.
    pub const SETTINGS: &'static str = PANEL_STATE_SETTINGS;

    /// Empty state object (no fragments). Unlike [`PanelState::default`] this
    /// is an object rather than `null`, so [`PanelState::is_null`] is false.
    #[must_use]
    pub fn new() -> Self {
        Self(Value::Object(Map::new()))
    }

    /// Build a state from optional fragments; `None` fragments are omitted.
    #[must_use]
    pub fn from_fragments(
        workspace: Option<Value>,
        persisted: Option<Value>,
        settings: Option<Value>,
    ) -> Self {
        let mut map = Map::new();
        if let Some(value) = workspace {
            map.insert(PANEL_STATE_WORKSPACE.to_string(), value);
        }
        if let Some(value) = persisted {
            map.insert(PANEL_STATE_PERSISTED.to_string(), value);
        }
        if let Some(value) = settings {
            map.insert(PANEL_STATE_SETTINGS.to_string(), value);
        }
        Self(Value::Object(map))
    }

    /// Whether this state is JSON `null` (the reset-workspace marker).
    #[must_use]
    pub fn is_null(&self) -> bool {
        self.0.is_null()
    }

    /// Look up a fragment by key. Missing fragments and JSON `null` values
    /// are both reported as `None`.
    #[must_use]
    pub fn fragment(&self, key: &str) -> Option<&Value> {
        self.0
            .as_object()?
            .get(key)
            .filter(|value| !value.is_null())
    }

    /// Insert or replace a fragment. A non-object state is replaced by a new
    /// object holding the fragment.
    pub fn set_fragment(&mut self, key: &str, value: Value) {
        if !self.0.is_object() {
            self.0 = Value::Object(Map::new());
        }
        if let Some(map) = self.0.as_object_mut() {
            map.insert(key.to_string(), value);
        }
    }

    /// Remove a fragment; no-op when absent or when the state is not an object.
    pub fn remove_fragment(&mut self, key: &str) {
        if let Some(map) = self.0.as_object_mut() {
            map.remove(key);
        }
    }

    /// Parse a typed fragment. Missing, `null` or malformed fragments yield
    /// `None` so callers can log and fall back to defaults.
    #[must_use]
    pub fn parse_fragment<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        let value = self.fragment(key)?;
        serde_json::from_value(value.clone()).ok()
    }

    /// Parse a typed fragment, falling back to `T::default()` when the
    /// fragment is missing or malformed.
    #[must_use]
    pub fn fragment_or_default<T: serde::de::DeserializeOwned + Default>(&self, key: &str) -> T {
        self.parse_fragment(key).unwrap_or_default()
    }

    /// Merge one object fragment into `target`, copying its keys. Missing or
    /// non-object fragments are ignored.
    pub fn merge_fragment(target: &mut Map<String, Value>, state: &PanelState, key: &str) {
        let Some(object) = state.fragment(key).and_then(Value::as_object) else {
            return;
        };
        for (name, value) in object {
            target.insert(name.clone(), value.clone());
        }
    }
}

/// Unified dockable panel content view matching `MetroTerm/src/lib/workspace/layout.ts` (`PanelView`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
pub enum DockPanelView {
    Explorer,
    Filer,
    Sender,
    Sessions,
    Monitor,
    Snippets,
    Tunnels,
    /// Extension panel registered through the app's panel plugin registry.
    /// Serializes as `{"Custom": "<id>"}`; builtin variants keep their
    /// historical plain-string wire format.
    Custom(&'static str),
}

/// Leaked once per config load; ids are bounded by the settings file.
fn leak_static_id(id: &str) -> &'static str {
    Box::leak(id.to_string().into_boxed_str())
}

impl<'de> Deserialize<'de> for DockPanelView {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct Visitor;

        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = DockPanelView;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a dock panel id or a {\"Custom\": id} object")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(match v {
                    "Explorer" => DockPanelView::Explorer,
                    "Filer" => DockPanelView::Filer,
                    "Sender" => DockPanelView::Sender,
                    "Sessions" => DockPanelView::Sessions,
                    "Monitor" => DockPanelView::Monitor,
                    "Snippets" => DockPanelView::Snippets,
                    "Tunnels" => DockPanelView::Tunnels,
                    other => DockPanelView::Custom(leak_static_id(other)),
                })
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let key: String = map
                    .next_key()?
                    .ok_or_else(|| serde::de::Error::invalid_length(0, &self))?;
                let value: String = map.next_value()?;
                if key == "Custom" {
                    Ok(DockPanelView::Custom(leak_static_id(&value)))
                } else {
                    Err(serde::de::Error::unknown_field(&key, &["Custom"]))
                }
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

impl DockPanelView {
    /// Exact 5-item switcher list shown in every pane's top-right `[⚙]` settings dropdown (`image-6.png`).
    pub const SWITCHER_VIEWS: [Self; 5] = [
        Self::Explorer,
        Self::Filer,
        Self::Sender,
        Self::Sessions,
        Self::Monitor,
    ];

    /// English catalog key; the app layer translates it with `term_i18n::i18n`.
    /// `Custom` panels carry their own stable id, which is also the display key.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Explorer => "Explorer",
            Self::Filer => "Files",
            Self::Sender => "Sender",
            Self::Sessions => "Session",
            Self::Monitor => "Monitor",
            Self::Snippets => "Snippets",
            Self::Tunnels => "Tunnels",
            Self::Custom(id) => id,
        }
    }

    /// Accent color for tabs and switcher rows.
    #[must_use]
    pub const fn swatch_color(self) -> ColorRgba {
        match self {
            Self::Explorer => ColorRgba::rgb(0x9ec458),
            Self::Filer => ColorRgba::rgb(0x47b897),
            Self::Sender => ColorRgba::rgb(0x4c96e8),
            Self::Sessions => ColorRgba::rgb(0x9d6fe8),
            Self::Monitor => ColorRgba::rgb(0xe08358),
            Self::Snippets => ColorRgba::rgb(0xc9b458),
            Self::Tunnels => ColorRgba::rgb(0x56adbc),
            // Neutral fallback; the app resolves extension panels through the
            // plugin registry for their real accent color.
            Self::Custom(_) => ColorRgba::rgb(0x8a9bb2),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::json;

    #[derive(Debug, Default, PartialEq, Deserialize)]
    struct WorkspaceFragment {
        filter: String,
    }

    #[test]
    fn default_state_is_null_with_no_fragments() {
        let state = PanelState::default();
        assert!(state.is_null());
        assert!(state.fragment(PANEL_STATE_WORKSPACE).is_none());
        assert!(state.fragment(PANEL_STATE_PERSISTED).is_none());
        assert!(state.fragment(PANEL_STATE_SETTINGS).is_none());
        assert_eq!(
            state.fragment_or_default::<WorkspaceFragment>(PANEL_STATE_WORKSPACE),
            WorkspaceFragment::default()
        );
    }

    #[test]
    fn fragments_serialize_with_only_present_keys() {
        let state = PanelState::from_fragments(
            Some(json!({"filter": "ssh"})),
            None,
            Some(json!({"explorer": {"profiles": []}})),
        );
        let value = serde_json::to_value(&state).expect("serialize panel state");
        assert_eq!(
            value,
            json!({
                "workspace": {"filter": "ssh"},
                "settings": {"explorer": {"profiles": []}}
            })
        );
        assert!(value.get("persisted").is_none());

        let decoded: PanelState = serde_json::from_value(value).expect("deserialize panel state");
        assert_eq!(decoded, state);
        assert_eq!(
            decoded.parse_fragment::<WorkspaceFragment>(PANEL_STATE_WORKSPACE),
            Some(WorkspaceFragment {
                filter: "ssh".into()
            })
        );
    }

    #[test]
    fn missing_and_malformed_fragments_fall_back_to_default() {
        let missing = PanelState::new();
        assert!(
            missing
                .parse_fragment::<WorkspaceFragment>(PANEL_STATE_WORKSPACE)
                .is_none()
        );
        assert_eq!(
            missing.fragment_or_default::<WorkspaceFragment>(PANEL_STATE_WORKSPACE),
            WorkspaceFragment::default()
        );

        let malformed = PanelState::from_fragments(
            Some(json!({"filter": 42})),
            Some(json!("not-an-object")),
            None,
        );
        assert!(
            malformed
                .parse_fragment::<WorkspaceFragment>(PANEL_STATE_WORKSPACE)
                .is_none()
        );
        assert_eq!(
            malformed.fragment_or_default::<WorkspaceFragment>(PANEL_STATE_WORKSPACE),
            WorkspaceFragment::default()
        );

        let null_fragment = PanelState(json!({"workspace": null}));
        assert!(null_fragment.fragment(PANEL_STATE_WORKSPACE).is_none());
    }

    #[test]
    fn set_and_remove_fragment_manage_the_object() {
        let mut state = PanelState::default();
        state.set_fragment(PANEL_STATE_WORKSPACE, json!({"filter": "a"}));
        assert!(!state.is_null());
        assert_eq!(
            state.fragment(PANEL_STATE_WORKSPACE),
            Some(&json!({"filter": "a"}))
        );
        state.remove_fragment(PANEL_STATE_WORKSPACE);
        assert!(state.fragment(PANEL_STATE_WORKSPACE).is_none());
        assert_eq!(state, PanelState::new());
    }

    #[test]
    fn merge_fragment_copies_object_keys_and_ignores_other_shapes() {
        let mut target = Map::new();
        target.insert("existing".into(), json!(1));

        let state = PanelState::from_fragments(
            Some(json!({"filter": "a"})),
            Some(json!({"filer_follow_terminal": true})),
            None,
        );
        PanelState::merge_fragment(&mut target, &state, PANEL_STATE_PERSISTED);
        assert_eq!(target.get("filer_follow_terminal"), Some(&json!(true)));
        assert_eq!(target.get("existing"), Some(&json!(1)));

        let scalar = PanelState::from_fragments(Some(json!("oops")), None, None);
        PanelState::merge_fragment(&mut target, &scalar, PANEL_STATE_WORKSPACE);
        assert_eq!(target.len(), 2);
    }

    #[test]
    fn dock_panel_metadata_and_wire_format_stay_compatible() {
        assert_eq!(
            DockPanelView::SWITCHER_VIEWS.map(DockPanelView::label),
            ["Explorer", "Files", "Sender", "Session", "Monitor"]
        );
        assert_eq!(DockPanelView::Tunnels.label(), "Tunnels");
        assert_eq!(DockPanelView::Custom("clock").label(), "clock");
        assert_ne!(
            DockPanelView::Explorer.swatch_color(),
            DockPanelView::Filer.swatch_color()
        );

        assert_eq!(
            serde_json::to_string(&DockPanelView::Explorer).expect("serialize builtin"),
            "\"Explorer\""
        );
        let decoded: DockPanelView =
            serde_json::from_str("\"Filer\"").expect("deserialize builtin");
        assert_eq!(decoded, DockPanelView::Filer);
        let custom: DockPanelView =
            serde_json::from_str("\"clock\"").expect("deserialize custom id");
        assert_eq!(custom, DockPanelView::Custom("clock"));
        assert_eq!(
            serde_json::to_string(&DockPanelView::Custom("clock")).expect("serialize custom"),
            "{\"Custom\":\"clock\"}"
        );
    }
}
