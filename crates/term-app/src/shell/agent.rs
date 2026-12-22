//! Bounded asynchronous playback of the upstream agent-notification PCM sounds.
//! Never writes terminal output or sound data to disk.
use serde::{Deserialize, Serialize};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentSound {
    Off,
    #[default]
    Ding,
    Chime,
    Bell,
    Marimba,
    Pop,
    Crystal,
}
impl AgentSound {
    #[allow(dead_code)]
    pub const ALL: [Self; 7] = [
        Self::Off,
        Self::Ding,
        Self::Chime,
        Self::Bell,
        Self::Marimba,
        Self::Pop,
        Self::Crystal,
    ];
    /// Sound picker choices; Off is controlled by the separate enable switch.
    pub const SELECTABLE: [Self; 6] = [
        Self::Ding,
        Self::Chime,
        Self::Bell,
        Self::Marimba,
        Self::Pop,
        Self::Crystal,
    ];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Ding => "Ding",
            Self::Chime => "Chime",
            Self::Bell => "Bell",
            Self::Marimba => "Marimba",
            Self::Pop => "Pop",
            Self::Crystal => "Crystal",
        }
    }
    fn data(self) -> Option<&'static [u8]> {
        Some(match self {
            Self::Off => return None,
            Self::Ding => include_bytes!("../../assets/sounds/ding.wav"),
            Self::Chime => include_bytes!("../../assets/sounds/chime.wav"),
            Self::Bell => include_bytes!("../../assets/sounds/bell.wav"),
            Self::Marimba => include_bytes!("../../assets/sounds/marimba.wav"),
            Self::Pop => include_bytes!("../../assets/sounds/pop.wav"),
            Self::Crystal => include_bytes!("../../assets/sounds/crystal.wav"),
        })
    }
}
static PLAYING: AtomicBool = AtomicBool::new(false);
static LAST_ALERT: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

/// Preview and agent notifications return a bounded result. Errors don't include terminal data.
pub fn play(sound: AgentSound, preview: bool) -> async_channel::Receiver<Result<(), String>> {
    let (tx, rx) = async_channel::bounded(1);
    let Some(data) = sound.data() else {
        let _ = tx.try_send(Ok(()));
        return rx;
    };
    if !preview {
        let mut last = LAST_ALERT.get_or_init(|| Mutex::new(None)).lock().unwrap();
        if last.is_some_and(|time| time.elapsed() < Duration::from_millis(1500)) {
            let _ = tx.try_send(Ok(()));
            return rx;
        }
        *last = Some(Instant::now());
    }
    if PLAYING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        let _ = tx.try_send(Err("Audio playback is already in progress.".into()));
        return rx;
    }
    let result_tx = tx.clone();
    if std::thread::Builder::new()
        .name("agent-sound".into())
        .spawn(move || {
            struct Guard;
            impl Drop for Guard {
                fn drop(&mut self) {
                    PLAYING.store(false, Ordering::Release);
                }
            }
            let _guard = Guard;
            let result = (|| {
                let (_stream, handle) = rodio::OutputStream::try_default()
                    .map_err(|_| "Audio output is unavailable.".to_owned())?;
                let sink = rodio::Sink::try_new(&handle)
                    .map_err(|_| "Audio output is unavailable.".to_owned())?;
                let source = rodio::Decoder::new(std::io::Cursor::new(data))
                    .map_err(|_| "Sound data is invalid.".to_owned())?;
                sink.append(source);
                sink.sleep_until_end();
                Ok(())
            })();
            drop(_guard);
            let _ = result_tx.try_send(result);
        })
        .is_err()
    {
        PLAYING.store(false, Ordering::Release);
        let _ = tx.try_send(Err("Could not start audio playback.".into()));
    }
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sound_selector_keeps_off_and_all_six_sounds_in_order() {
        assert_eq!(
            AgentSound::SELECTABLE.map(AgentSound::label),
            ["Ding", "Chime", "Bell", "Marimba", "Pop", "Crystal"]
        );
        assert_eq!(
            AgentSound::ALL.map(AgentSound::label),
            ["Off", "Ding", "Chime", "Bell", "Marimba", "Pop", "Crystal"]
        );
    }
    #[test]
    fn bundled_audio_decodes_and_off_has_no_data() {
        assert!(AgentSound::Off.data().is_none());
        for sound in AgentSound::ALL.into_iter().skip(1) {
            assert!(
                rodio::Decoder::new(std::io::Cursor::new(sound.data().unwrap())).is_ok(),
                "{}",
                sound.label()
            );
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
#[test]
#[ignore = "requires an isolated ALSA output, e.g. the null plugin"]
fn plays_pcm_through_available_output_and_honors_off() {
    assert!(play(AgentSound::Off, true).recv_blocking().unwrap().is_ok());
    for sound in AgentSound::ALL.into_iter().skip(1) {
        play(sound, true).recv_blocking().unwrap().unwrap();
    }
}

use super::*;

impl Workbench {
    /// Only the active tab in a focused, visible, unlocked window is considered viewed.
    pub(in crate::shell) fn update_agent_viewed(&self, active: bool, visible: bool, cx: &App) {
        for workspace in &self.windows {
            if let Some(state) = &workspace.state {
                for tab in &state.tabs {
                    tab.primary_view.read(cx).session.set_agent_viewed(false);
                }
            }
        }
        for (index, tab) in self.tabs.iter().enumerate() {
            tab.primary_view.read(cx).session.set_agent_viewed(
                index == self.active_tab_idx
                    && active
                    && visible
                    && self.lock_state.lock_view.is_none(),
            );
        }
    }
}

pub(in crate::shell) fn session_agent_state_label(state: &str) -> String {
    let label = match state {
        "working" => i18n("Working"),
        "blocked" => i18n("Needs input"),
        "done" => i18n("Done"),
        "idle" => i18n("Idle"),
        _ => i18n("Unknown"),
    };
    label.to_uppercase()
}

// CSS cubic-bezier(0.65, 0, 0.35, 1), used on each upstream keyframe segment.
fn agent_ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..18 {
        let u = (lo + hi) * 0.5;
        let x = 3.0 * (1.0 - u).powi(2) * u * 0.65 + 3.0 * (1.0 - u) * u.powi(2) * 0.35 + u.powi(3);
        if x < t {
            lo = u;
        } else {
            hi = u;
        }
    }
    let u = (lo + hi) * 0.5;
    3.0 * (1.0 - u) * u.powi(2) + u.powi(3)
}

fn agent_working_pose(t: f32) -> (f32, f32, bool) {
    let t = t.clamp(0.0, 1.0);
    let (turn, scale) = if t < 0.45 {
        let eased = agent_ease(t / 0.45);
        (eased, 1.0 - 0.18 * eased)
    } else if t < 0.60 {
        (1.0, 0.82 + 0.18 * agent_ease((t - 0.45) / 0.15))
    } else {
        (1.0, 1.0)
    };
    (turn * std::f32::consts::FRAC_PI_2, scale, t >= 0.5)
}

const AGENT_ICON_SLOT: f32 = 15.0;
const AGENT_ICON_SIZE: f32 = 12.0;

fn agent_working_icon(idx: usize, color: Hsla) -> AnyElement {
    div()
        .relative()
        .size(px(AGENT_ICON_SLOT))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .with_animation(
            ("agent-working-spark", idx),
            Animation::new(Duration::from_millis(1400))
                .repeat()
                .with_max_fps(30.0),
            move |el, phase| {
                let (angle, scale, small_visible) = agent_working_pose(phase);
                el.child(
                    create_icon(IconName::AgentSparkle, AGENT_ICON_SIZE, color)
                        .with_transformation(
                            gpui::Transformation::rotate(gpui::radians(angle))
                                .with_scaling(size(scale, scale)),
                        ),
                )
                .when(small_visible, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px((AGENT_ICON_SLOT - AGENT_ICON_SIZE) / 2.0))
                            .left(px((AGENT_ICON_SLOT - AGENT_ICON_SIZE) / 2.0))
                            .child(create_icon(
                                IconName::AgentSparkleSmall,
                                AGENT_ICON_SIZE,
                                color,
                            )),
                    )
                })
            },
        )
        .into_any_element()
}

fn agent_state_icon(state: &str) -> IconName {
    match state {
        "blocked" => IconName::AgentInput,
        "done" => IconName::AgentDone,
        _ => IconName::AgentSparkle,
    }
}

// Upstream's nudge keyframes (the long pause is intentional).
fn agent_nudge_offset(t: f32) -> f32 {
    let keys = [
        (0.72_f32, 0.0_f32),
        (0.76, -1.5),
        (0.80, 1.5),
        (0.84, -1.0),
        (0.88, 0.5),
        (1.0, 0.0),
    ];
    if t <= keys[0].0 {
        return 0.0;
    }
    for pair in keys.windows(2) {
        if t <= pair[1].0 {
            let f = agent_ease((t - pair[0].0) / (pair[1].0 - pair[0].0));
            return pair[0].1 + (pair[1].1 - pair[0].1) * f;
        }
    }
    0.0
}

pub(in crate::shell) fn agent_state_indicator(
    idx: usize,
    state: &str,
    ui: &UiTokens,
) -> AnyElement {
    if state == "working" {
        return agent_working_icon(idx, to_hsla(ui.status_connecting));
    }
    let kind = agent_state_icon(state);
    let color = to_hsla(match state {
        "blocked" => ui.agent_blocked_ink,
        "done" => ui.accent_online,
        _ => ui.muted,
    });
    let slot = || div().relative().size(px(AGENT_ICON_SLOT)).flex_shrink_0();
    let inset = (AGENT_ICON_SLOT - AGENT_ICON_SIZE) / 2.0;
    match state {
        "blocked" => slot()
            .with_animation(
                ("agent-blocked-icon", idx),
                Animation::new(Duration::from_millis(2800))
                    .repeat()
                    .with_max_fps(30.0),
                move |el, phase| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(inset))
                            .left(px(inset + agent_nudge_offset(phase)))
                            .child(create_icon(kind, AGENT_ICON_SIZE, color)),
                    )
                },
            )
            .into_any_element(),
        "done" => slot()
            .with_animation(
                ("agent-done-icon", idx),
                Animation::new(Duration::from_millis(450)).with_max_fps(30.0),
                move |el, phase| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(inset))
                            .left(px(inset))
                            .h(px(AGENT_ICON_SIZE))
                            .w(px(AGENT_ICON_SIZE * agent_ease(phase)))
                            .overflow_hidden()
                            .child(create_icon(kind, AGENT_ICON_SIZE, color)),
                    )
                },
            )
            .into_any_element(),
        _ => slot()
            .flex()
            .items_center()
            .justify_center()
            .child(create_icon(kind, AGENT_ICON_SIZE, color))
            .into_any_element(),
    }
}

#[cfg(test)]
mod agent_indicator_tests {
    use super::*;

    #[test]
    fn state_icons_and_nudge_match_their_roles() {
        assert_eq!(agent_state_icon("working"), IconName::AgentSparkle);
        assert_eq!(agent_state_icon("idle"), IconName::AgentSparkle);
        assert_eq!(agent_state_icon("unknown"), IconName::AgentSparkle);
        assert_eq!(agent_state_icon("blocked"), IconName::AgentInput);
        assert_eq!(agent_state_icon("done"), IconName::AgentDone);
        assert_eq!(agent_nudge_offset(0.5), 0.0);
        assert!((agent_nudge_offset(0.76) + 1.5).abs() < 0.001);
        assert!((agent_nudge_offset(0.80) - 1.5).abs() < 0.001);
        assert!(agent_nudge_offset(1.0).abs() < 0.001);
    }

    #[test]
    fn working_star_follows_upstream_keyframes() {
        let (a0, s0, b0) = agent_working_pose(0.0);
        let (a45, s45, b45) = agent_working_pose(0.45);
        let (a50, _, b50) = agent_working_pose(0.5);
        let (a60, s60, _) = agent_working_pose(0.6);
        let (a95, s95, b95) = agent_working_pose(0.95);
        assert!(a0.abs() < 0.0001 && (s0 - 1.0).abs() < 0.0001 && !b0);
        assert!((a45 - std::f32::consts::FRAC_PI_2).abs() < 0.0001);
        assert!((s45 - 0.82).abs() < 0.0001 && !b45);
        assert!((a50 - a45).abs() < 0.0001 && b50);
        assert!((a60 - a95).abs() < 0.0001 && (s60 - 1.0).abs() < 0.0001);
        assert!((s95 - 1.0).abs() < 0.0001 && b95);
        assert!((agent_ease(0.5) - 0.5).abs() < 0.0001);
        assert!(agent_ease(0.25) < 0.25 && agent_ease(0.75) > 0.75);
    }
}
