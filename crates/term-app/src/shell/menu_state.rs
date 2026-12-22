//! 顶部菜单/子菜单的弹出与动画状态。
//!
//! 从 `Workbench` 中抽出，减少 `Workbench` 的字段数量。

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, Pixels};

use super::{SubMenuId, TopMenu};

/// 顶部菜单的交互状态。由 `Workbench` 持有。
pub(crate) struct MenuState {
    pub(crate) open_menu: Option<TopMenu>,
    pub(crate) top_menu_bounds: [Rc<Cell<Option<Bounds<Pixels>>>>; 6],
    pub(crate) native_submenu_generation: u64,
    pub(crate) open_submenu: Option<(SubMenuId, f32)>,
    pub(crate) hovered_menu_code: Option<u16>,
    pub(crate) menu_anim_seq: u64,
    pub(crate) focus_menu_revealed: bool,
    pub(crate) window_menu_x: f32,
    pub(crate) window_menu_y: f32,
}

impl MenuState {
    pub(crate) fn new() -> Self {
        Self {
            open_menu: None,
            top_menu_bounds: std::array::from_fn(|_| Rc::new(Cell::new(None))),
            native_submenu_generation: 0,
            open_submenu: None,
            hovered_menu_code: None,
            menu_anim_seq: 1,
            focus_menu_revealed: false,
            window_menu_x: 0.0,
            window_menu_y: 0.0,
        }
    }
}
