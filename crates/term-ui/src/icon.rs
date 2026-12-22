//! Embedded Metro SVG icons: a single registry provides typed names, assets and rendering.
//!
//! The GPUI `AssetSource` registry approach is adapted from zeron
//! (`crates/ui/src/icons.rs`), copyright 2026 Wing, MIT; see ZERON-MIT-LICENSE.
//! Artwork retains MetroTerm's sharp Metro style; no Solar assets are included.
//! Original icons adapted from `MetroTerm/src/components/common/Icon.tsx` (Apache-2.0).

use std::borrow::Cow;

use gpui::{AssetSource, Hsla, Result, SharedString, Styled, Svg, px, svg};

// One authoritative table defines names, asset paths, and embedded bytes. Files are
// immutable at runtime, so callers never depend on a working directory or network.
macro_rules! icon_assets {
    ($(($name:ident, $file:literal)),+ $(,)?) => {
        /// Identifiers for the bundled sharp Metro SVG icon set.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum IconName { $($name),+ }

        impl IconName {
            /// Every icon in registry order.
            pub const ALL: &'static [Self] = &[$(Self::$name),+];

            /// Stable GPUI asset path for this icon.
            #[must_use]
            pub const fn path(self) -> &'static str {
                match self { $(Self::$name => concat!("icons/", $file, ".svg")),+ }
            }

            /// The original embedded SVG bytes, also available without an asset source.
            #[must_use]
            pub const fn svg_bytes(self) -> &'static [u8] {
                match self { $(Self::$name => include_bytes!(concat!("../assets/icons/", $file, ".svg"))),+ }
            }
        }

        /// GPUI asset source for embedded Metro icons. Register at application startup.
        #[derive(Clone, Copy, Debug, Default)]
        pub struct IconAssets;

        impl AssetSource for IconAssets {
            fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
                Ok(match path {
                    $(concat!("icons/", $file, ".svg") => Some(Cow::Borrowed(
                        include_bytes!(concat!("../assets/icons/", $file, ".svg")).as_slice(),
                    )),)+
                    _ => None,
                })
            }

            fn list(&self, prefix: &str) -> Result<Vec<SharedString>> {
                Ok(IconName::ALL.iter().map(|icon| icon.path())
                    .filter(|path| path.starts_with(prefix)).map(SharedString::from).collect())
            }
        }
    };
}

icon_assets!(
    (Minimize, "minimize"),
    (Maximize, "maximize"),
    (Restore, "restore"),
    (Close, "close"),
    (ChevronDown, "chevron-down"),
    (ChevronUp, "chevron-up"),
    (ChevronRight, "chevron-right"),
    (StepperUp, "stepper-up"),
    (StepperDown, "stepper-down"),
    (ArrowUp, "arrow-up"),
    (ArrowRight, "arrow-right"),
    (ArrowDown, "arrow-down"),
    (Plus, "plus"),
    (Refresh, "refresh"),
    (Copy, "copy"),
    (Search, "search"),
    (Filter, "filter"),
    (List, "list"),
    (Settings, "settings"),
    (Kebab, "kebab"),
    (Play, "play"),
    (Pause, "pause"),
    (Stop, "stop"),
    (Star, "star"),
    (AgentSparkle, "agent-sparkle"),
    (AgentSparkleSmall, "agent-sparkle-small"),
    (AgentInput, "agent-input"),
    (AgentDone, "agent-done"),
    (StarFilled, "star-filled"),
    (Lock, "lock"),
    (Sun, "sun"),
    (Moon, "moon"),
    (Crown, "crown"),
    (Folder, "folder"),
    (FolderFilled, "folder-filled"),
    (FolderLink, "folder-link"),
    (FileLink, "file-link"),
    (FolderPlus, "folder-plus"),
    (FolderMove, "folder-move"),
    (FolderCopy, "folder-copy"),
    (Home, "home"),
    (Trash, "trash"),
    (Eye, "eye"),
    (EyeOff, "eye-off"),
    (File, "file"),
    (Link, "link"),
    (Terminal, "terminal"),
    (Server, "server"),
    (Serial, "serial"),
    (SplitRow, "split-row"),
    (SplitColumn, "split-column"),
    (Layout, "layout"),
    (Fullscreen, "fullscreen"),
    (FullscreenExit, "fullscreen-exit"),
    (Tunnel, "tunnel"),
    (Focus, "focus"),
    (Activity, "activity"),
    (History, "history"),
    (Unplug, "unplug"),
    (Save, "save"),
    (Send, "send"),
    (Download, "download"),
    (Upload, "upload"),
    (Proxy, "proxy"),
    (Log, "log"),
    (ZoomIn, "zoom-in"),
    (ZoomOut, "zoom-out"),
    (Info, "info"),
    (Rename, "rename"),
    (PathToTerminal, "path-to-terminal"),
    (TerminalFolder, "terminal-folder"),
    (Follow, "follow"),
    (Check, "check"),
);

/// Create an untinted icon from the registered source; callers can set size and text color.
#[must_use]
pub fn icon(name: IconName) -> Svg {
    svg().path(name.path()).flex_shrink_0()
}

/// Create a Metro icon with a size and theme-provided tint.
#[must_use]
pub fn create_icon(name: IconName, size_px: f32, color: Hsla) -> Svg {
    icon(name).size(px(size_px)).text_color(color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_icon_has_a_unique_loadable_asset_path_and_valid_svg() {
        let mut paths = HashSet::new();
        let assets = IconAssets;
        for &name in IconName::ALL {
            let path = name.path();
            assert!(paths.insert(path), "duplicate asset path {path}");
            let bytes = assets.load(path).unwrap().expect("missing icon");
            assert_eq!(bytes.as_ref(), name.svg_bytes());
            let xml = std::str::from_utf8(bytes.as_ref()).expect("valid utf8 svg");
            assert!(xml.starts_with("<svg ") && xml.ends_with("</svg>"));
            assert!(xml.contains("viewBox=\"0 0 16 16\""));
        }
        assert_eq!(assets.list("icons/").unwrap().len(), IconName::ALL.len());
        assert!(assets.load("icons/missing.svg").unwrap().is_none());
        assert!(assets.load("../icons/copy.svg").unwrap().is_none());
        assert!(assets.list("unknown/").unwrap().is_empty());
        assert_eq!(
            assets.list("icons/copy").unwrap(),
            vec![SharedString::from(IconName::Copy.path())]
        );
    }

    #[test]
    fn right_arrow_matches_original_metroterm_path() {
        let icon = std::str::from_utf8(IconName::ArrowRight.svg_bytes()).unwrap();
        assert!(icon.contains("M3 8h9.5M8.5 4l4 4-4 4"));
    }
}
