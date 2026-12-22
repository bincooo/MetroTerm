//! Terminal output-highlight semantics and colors from the three Metro schemes.
use super::{ColorRgba, MetroThemeMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeywordKind {
    Error,
    Warning,
    Success,
    Stopped,
    Info,
    Debug,
    Address,
    Time,
    Uuid,
    String,
    Number,
    Bracket,
    Option,
    Permission,
    Prompt,
}

impl MetroThemeMode {
    #[must_use]
    pub const fn keyword_color(self, kind: KeywordKind) -> ColorRgba {
        use KeywordKind::*;
        let hex = match (self, kind) {
            (Self::Light, Error | Prompt) => 0xc4265e,
            (Self::Light, Warning | String) => 0x8a6d00,
            (Self::Light, Success | Time | Bracket) => 0x5c8a00,
            (Self::Light, Stopped | Uuid | Option) => 0xb35c00,
            (Self::Light, Info) => 0x3d55c4,
            (Self::Light, Debug) => 0x8a8a8a,
            (Self::Light, Address | Number) => 0x7a4fc4,
            (Self::Light, Permission) => 0x7a7a7a,
            (Self::Gold, Warning) => 0xf0cf6a,
            (Self::Gold, Stopped | Uuid | Option) => 0xe8a33d,
            (Self::Gold, Debug) => 0x7d7461,
            (Self::Gold, String) => 0xe6c86e,
            (Self::Gold, Permission) => 0x8c8473,
            (_, Error | Prompt) => 0xf92672,
            (_, Warning | String) => 0xe6db74,
            (_, Success | Time | Bracket) => 0xa6e22e,
            (_, Stopped | Uuid | Option) => 0xfd971f,
            (_, Info) => 0x819aff,
            (_, Debug) => 0x75715e,
            (_, Address | Number) => 0xae81ff,
            (_, Permission) => 0x8a8a8a,
        };
        ColorRgba::rgb(hex)
    }
}
