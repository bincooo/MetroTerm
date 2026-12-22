//! Pure terminal-pane navigation and split-tree transformations.
use super::TerminalSplit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell) enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub(in crate::shell) fn from_key(key: &str) -> Option<Self> {
        match key {
            "left" | "arrowleft" => Some(Self::Left),
            "right" | "arrowright" => Some(Self::Right),
            "up" | "arrowup" => Some(Self::Up),
            "down" | "arrowdown" => Some(Self::Down),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Area letter for a pane's position in depth-first split order (left/top
/// panes before right/bottom): 0 → "A", 25 → "Z", 26 → "AA", 27 → "AB".
pub(in crate::shell) fn split_area_label(index: usize) -> String {
    let mut n = index;
    let mut chars = Vec::new();
    loop {
        chars.push(char::from(b'A' + (n % 26) as u8));
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    chars.reverse();
    chars.into_iter().collect()
}

impl TerminalSplit {
    fn pane_rects<'a>(&'a self, rect: Rect, out: &mut Vec<(&'a str, Rect)>) {
        match self {
            Self::Leaf { tab, .. } => out.push((tab, rect)),
            Self::Branch {
                vertical,
                ratio,
                first,
                second,
            } => {
                let r = ratio.clamp(0.12, 0.88);
                if *vertical {
                    let height = rect.h * r;
                    first.pane_rects(Rect { h: height, ..rect }, out);
                    second.pane_rects(
                        Rect {
                            y: rect.y + height,
                            h: rect.h - height,
                            ..rect
                        },
                        out,
                    );
                } else {
                    let width = rect.w * r;
                    first.pane_rects(Rect { w: width, ..rect }, out);
                    second.pane_rects(
                        Rect {
                            x: rect.x + width,
                            w: rect.w - width,
                            ..rect
                        },
                        out,
                    );
                }
            }
        }
    }

    /// Select a physically adjacent pane, preferring the greatest shared edge.
    pub(in crate::shell) fn adjacent(&self, id: &str, direction: Direction) -> Option<String> {
        const EPS: f32 = 1e-6;
        let mut panes = Vec::new();
        self.pane_rects(
            Rect {
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 1.0,
            },
            &mut panes,
        );
        let active = match self.leaf_for(id)? {
            Self::Leaf { tab, .. } => tab,
            _ => return None,
        };
        let at = panes.iter().find(|(tab, _)| *tab == active)?.1;
        panes
            .into_iter()
            .filter_map(|(tab, rect)| {
                if tab == active {
                    return None;
                }
                let (touches, overlap) = match direction {
                    Direction::Left => (
                        (rect.x + rect.w - at.x).abs() < EPS,
                        (at.y + at.h).min(rect.y + rect.h) - at.y.max(rect.y),
                    ),
                    Direction::Right => (
                        (at.x + at.w - rect.x).abs() < EPS,
                        (at.y + at.h).min(rect.y + rect.h) - at.y.max(rect.y),
                    ),
                    Direction::Up => (
                        (rect.y + rect.h - at.y).abs() < EPS,
                        (at.x + at.w).min(rect.x + rect.w) - at.x.max(rect.x),
                    ),
                    Direction::Down => (
                        (at.y + at.h - rect.y).abs() < EPS,
                        (at.x + at.w).min(rect.x + rect.w) - at.x.max(rect.x),
                    ),
                };
                (touches && overlap > EPS).then_some((tab, overlap))
            })
            .fold(None, |best, candidate| match best {
                Some((_, overlap)) if overlap >= candidate.1 => best,
                _ => Some(candidate),
            })
            .map(|(tab, _)| tab.to_owned())
    }

    /// Move the nearest ancestor splitter with matching orientation.
    pub(in crate::shell) fn resize_toward(
        &mut self,
        id: &str,
        direction: Direction,
        step: f32,
    ) -> bool {
        match self {
            Self::Leaf { .. } => false,
            Self::Branch {
                vertical,
                ratio,
                first,
                second,
            } => {
                let child = if first.contains(id) {
                    first
                } else if second.contains(id) {
                    second
                } else {
                    return false;
                };
                if child.resize_toward(id, direction, step) {
                    return true;
                }
                let want_vertical = matches!(direction, Direction::Up | Direction::Down);
                if *vertical != want_vertical {
                    return false;
                }
                let delta = if matches!(direction, Direction::Left | Direction::Up) {
                    -step.abs()
                } else {
                    step.abs()
                };
                *ratio = (*ratio + delta).clamp(0.12, 0.88);
                true
            }
        }
    }

    /// Reorder a tab or move it to another group without changing the underlying session.
    pub(in crate::shell) fn move_tab(&mut self, source: &str, target: &str, before: bool) -> bool {
        if source == target || !self.contains(source) || !self.contains(target) {
            return false;
        }
        if self
            .leaf_for(source)
            .is_some_and(|leaf| leaf.contains(target))
        {
            fn reorder(node: &mut TerminalSplit, source: &str, target: &str, before: bool) -> bool {
                match node {
                    TerminalSplit::Leaf { tab, tabs }
                        if tabs.iter().any(|id| id == source)
                            && tabs.iter().any(|id| id == target) =>
                    {
                        tabs.retain(|id| id != source);
                        let index = tabs
                            .iter()
                            .position(|id| id == target)
                            .expect("target exists");
                        tabs.insert(index + usize::from(!before), source.to_owned());
                        *tab = source.to_owned();
                        true
                    }
                    TerminalSplit::Leaf { .. } => false,
                    TerminalSplit::Branch { first, second, .. } => {
                        reorder(first, source, target, before)
                            || reorder(second, source, target, before)
                    }
                }
            }
            return reorder(self, source, target, before);
        }
        let Some(mut next) = self.clone().without(source) else {
            return false;
        };
        fn insert(node: &mut TerminalSplit, source: &str, target: &str, before: bool) -> bool {
            match node {
                TerminalSplit::Leaf { tab, tabs } if tabs.iter().any(|id| id == target) => {
                    let index = tabs
                        .iter()
                        .position(|id| id == target)
                        .expect("target exists");
                    tabs.insert(index + usize::from(!before), source.to_owned());
                    *tab = source.to_owned();
                    true
                }
                TerminalSplit::Leaf { .. } => false,
                TerminalSplit::Branch { first, second, .. } => {
                    insert(first, source, target, before) || insert(second, source, target, before)
                }
            }
        }
        if !insert(&mut next, source, target, before) {
            return false;
        }
        *self = next;
        true
    }

    /// Swap complete tab groups; tab entities and connections are not recreated.
    pub(in crate::shell) fn swap_panes(&mut self, a: &str, b: &str) -> bool {
        let Some(first) = self.leaf_for(a).cloned() else {
            return false;
        };
        let Some(second) = self.leaf_for(b).cloned() else {
            return false;
        };
        if first.contains(b) {
            return false;
        }
        fn replace(
            tree: &mut TerminalSplit,
            a: &str,
            b: &str,
            first: &TerminalSplit,
            second: &TerminalSplit,
        ) {
            match tree {
                TerminalSplit::Leaf { .. } if tree.contains(a) => *tree = second.clone(),
                TerminalSplit::Leaf { .. } if tree.contains(b) => *tree = first.clone(),
                TerminalSplit::Leaf { .. } => {}
                TerminalSplit::Branch {
                    first: left,
                    second: right,
                    ..
                } => {
                    replace(left, a, b, first, second);
                    replace(right, a, b, first, second);
                }
            }
        }
        replace(self, a, b, &first, &second);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn tree() -> TerminalSplit {
        let mut left = TerminalSplit::leaf("a".into());
        left.add_to_group("a", "a2".into());
        TerminalSplit::Branch {
            vertical: false,
            ratio: 0.5,
            first: Box::new(left),
            second: Box::new(TerminalSplit::Branch {
                vertical: true,
                ratio: 0.6,
                first: Box::new(TerminalSplit::leaf("b".into())),
                second: Box::new(TerminalSplit::leaf("c".into())),
            }),
        }
    }
    #[test]
    fn split_area_labels_run_a_to_z_then_double_letters() {
        assert_eq!(split_area_label(0), "A");
        assert_eq!(split_area_label(1), "B");
        assert_eq!(split_area_label(25), "Z");
        assert_eq!(split_area_label(26), "AA");
        assert_eq!(split_area_label(27), "AB");
        assert_eq!(split_area_label(51), "AZ");
        assert_eq!(split_area_label(52), "BA");
    }

    #[test]
    fn leaf_count_matches_the_number_of_split_panes() {
        assert_eq!(tree().leaf_count(), 3);
        assert_eq!(TerminalSplit::leaf("solo".into()).leaf_count(), 1);
    }

    #[test]
    fn navigation_requires_touching_edge_and_prefers_overlap() {
        let t = tree();
        assert_eq!(t.adjacent("a2", Direction::Right).as_deref(), Some("b"));
        assert_eq!(t.adjacent("b", Direction::Down).as_deref(), Some("c"));
        assert_eq!(t.adjacent("c", Direction::Left).as_deref(), Some("a2"));
        assert_eq!(t.adjacent("b", Direction::Up), None);
        assert_eq!(t.adjacent("missing", Direction::Left), None);
    }
    #[test]
    fn resize_nearest_matching_ancestor_and_clamp() {
        let mut t = tree();
        assert!(t.resize_toward("c", Direction::Up, 0.1));
        assert!(t.resize_toward("c", Direction::Right, 0.03));
        if let TerminalSplit::Branch { ratio, second, .. } = &t {
            assert!((*ratio - 0.53).abs() < 0.00001);
            if let TerminalSplit::Branch { ratio, .. } = second.as_ref() {
                assert!((*ratio - 0.5).abs() < 0.00001)
            } else {
                panic!("missing nested split")
            }
        } else {
            panic!("missing root")
        }
        assert!(t.resize_toward("a", Direction::Left, 100.0));
        if let TerminalSplit::Branch { ratio, .. } = t {
            assert_eq!(ratio, 0.12)
        } else {
            panic!("missing root")
        }
    }
    #[test]
    fn move_tab_reorders_groups_and_prunes_empty_panes() {
        let mut t = tree();
        assert!(t.move_tab("a2", "a", true));
        assert_eq!(t.group("a"), Some(vec!["a2".into(), "a".into()]));
        assert!(t.move_tab("a2", "c", false));
        assert_eq!(t.group("a"), Some(vec!["a".into()]));
        assert_eq!(t.group("c"), Some(vec!["c".into(), "a2".into()]));
        assert!(t.move_tab("a", "b", true));
        assert_eq!(t.group("b"), Some(vec!["a".into(), "b".into()]));
        let mut leaves = Vec::new();
        t.leaves(&mut leaves);
        assert_eq!(leaves, ["a", "a2"]);
        assert!(!t.move_tab("a", "a", true));
        assert!(!t.move_tab("missing", "b", true));
        assert!(!t.move_tab("a", "missing", true));
    }

    #[test]
    fn moving_active_tab_focuses_the_next_sibling() {
        let mut t = tree();
        assert!(t.add_to_group("a", "a3".into()));
        assert!(t.select("a2"));
        assert!(t.move_tab("a2", "b", true));
        let mut leaves = Vec::new();
        t.leaves(&mut leaves);
        assert_eq!(leaves, ["a3", "a2", "c"]);
    }

    #[test]
    fn swap_keeps_all_tabs_and_active_selections() {
        let mut t = tree();
        assert!(t.swap_panes("a", "c"));
        let mut leaves = Vec::new();
        t.leaves(&mut leaves);
        assert_eq!(leaves, ["c", "b", "a2"]);
        assert_eq!(t.group("a2").unwrap(), ["a", "a2"]);
        assert!(!t.swap_panes("a", "a2"));
        assert!(!t.swap_panes("a", "missing"));
    }
}
