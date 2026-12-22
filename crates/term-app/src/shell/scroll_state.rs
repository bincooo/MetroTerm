//! 滚动句柄子状态：各面板的 `ScrollHandle` 与滚动辅助状态。
//!
//! 从 `Workbench` 中抽出，减少 `Workbench` 的字段数量。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use gpui::ScrollHandle;

/// 面板滚动句柄集合。由 `Workbench` 持有。
pub(crate) struct ScrollState {
    pub(crate) pane_tab_scroll: RefCell<HashMap<(usize, usize), (ScrollHandle, String)>>,
    pub(crate) status_workspace_scroll: ScrollHandle,
    pub(crate) status_workspace_active: Cell<Option<usize>>,
    pub(crate) scroll_snippets: ScrollHandle,
}

impl ScrollState {
    pub(crate) fn new() -> Self {
        Self {
            pane_tab_scroll: RefCell::new(HashMap::new()),
            status_workspace_scroll: ScrollHandle::new(),
            status_workspace_active: Cell::new(None),
            scroll_snippets: ScrollHandle::new(),
        }
    }
}
