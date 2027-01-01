use eframe::egui::{self, Color32, Rect, Ui, Vec2, vec2};

#[derive(Clone, Copy)]
pub enum Axis {
    Columns,
    Rows,
}

const GAP: f32 = 8.;
const MIN: Vec2 = vec2(180., 100.);

enum Node {
    Pane(u64),
    Pair {
        axis: Axis,
        ratio: f32,
        children: Box<[Node; 2]>,
    },
}

impl Node {
    fn contains(&self, id: u64) -> bool {
        match self {
            Self::Pane(p) => *p == id,
            Self::Pair { children, .. } => children.iter().any(|n| n.contains(id)),
        }
    }
    fn ids(&self, out: &mut Vec<u64>) {
        match self {
            Self::Pane(id) => out.push(*id),
            Self::Pair { children, .. } => children.iter().for_each(|n| n.ids(out)),
        }
    }
    fn split(&mut self, id: u64, new: u64, axis: Axis) -> bool {
        match self {
            Self::Pane(p) if *p == id => {
                *self = Self::Pair {
                    axis,
                    ratio: 0.5,
                    children: Box::new([Self::Pane(id), Self::Pane(new)]),
                };
                true
            }
            Self::Pane(_) => false,
            Self::Pair { children, .. } => children.iter_mut().any(|n| n.split(id, new, axis)),
        }
    }
    // Drop empty branches, preserving the surviving subtree and its divider ratios.
    fn retain(&mut self, keep: &impl Fn(u64) -> bool) -> bool {
        match self {
            Self::Pane(id) => keep(*id),
            Self::Pair { children, .. } => {
                match (children[0].retain(keep), children[1].retain(keep)) {
                    (true, true) => true,
                    (false, false) => false,
                    (keep_first, _) => {
                        let survivor = if keep_first {
                            &mut children[0]
                        } else {
                            &mut children[1]
                        };
                        *self = std::mem::replace(survivor, Self::Pane(0));
                        true
                    }
                }
            }
        }
    }
    fn minimum(&self) -> Vec2 {
        match self {
            Self::Pane(_) => MIN,
            Self::Pair { axis, children, .. } => {
                let a = children[0].minimum();
                let b = children[1].minimum();
                match axis {
                    Axis::Columns => vec2(a.x + GAP + b.x, a.y.max(b.y)),
                    Axis::Rows => vec2(a.x.max(b.x), a.y + GAP + b.y),
                }
            }
        }
    }
    fn layout(
        &mut self,
        ui: &Ui,
        rect: Rect,
        key: egui::Id,
        out: &mut Vec<(u64, Rect)>,
        light: bool,
    ) {
        match self {
            Self::Pane(id) => out.push((*id, rect)),
            Self::Pair {
                axis,
                ratio,
                children,
            } => {
                let rows = matches!(axis, Axis::Rows);
                let d = usize::from(rows);
                let space = rect.size()[d] - GAP;
                let lo = children[0].minimum()[d];
                let hi = (space - children[1].minimum()[d]).max(lo);
                let mut first = (*ratio * space).clamp(lo, hi);
                let mut gap = rect;
                gap.min[d] += first;
                gap.max[d] = gap.min[d] + GAP;
                let handle = ui
                    .interact(gap, key, egui::Sense::click_and_drag())
                    .on_hover_cursor(if rows {
                        egui::CursorIcon::ResizeVertical
                    } else {
                        egui::CursorIcon::ResizeHorizontal
                    })
                    .on_hover_text("拖动调整大小，双击均分");
                if handle.dragged() || handle.double_clicked() {
                    let pos = if handle.double_clicked() {
                        space / 2.
                    } else {
                        handle
                            .interact_pointer_pos()
                            .map_or(first, |p| p[d] - rect.min[d] - GAP / 2.)
                    };
                    first = pos.clamp(lo, hi);
                    *ratio = first / space;
                    gap.min[d] = rect.min[d] + first;
                    gap.max[d] = gap.min[d] + GAP;
                    ui.ctx().request_repaint();
                }
                let hot = handle.hovered() || handle.dragged();
                let grip = if rows { vec2(34., 3.) } else { vec2(3., 34.) };
                let p = ui.painter();
                p.rect_filled(
                    gap,
                    0.,
                    if hot {
                        crate::BLUE
                    } else if light {
                        crate::palette::BORDER
                    } else {
                        Color32::from_white_alpha(37)
                    },
                );
                p.rect_filled(
                    Rect::from_center_size(gap.center(), grip),
                    1.,
                    if hot {
                        Color32::WHITE
                    } else if light {
                        crate::QUIET
                    } else {
                        crate::palette::NIGHT_QUIET
                    },
                );
                let mut a = rect;
                let mut b = rect;
                a.max[d] = gap.min[d];
                b.min[d] = gap.max[d];
                children[0].layout(ui, a, key.with(0), out, light);
                children[1].layout(ui, b, key.with(1), out, light);
            }
        }
    }
}

#[derive(Default)]
pub struct Splits {
    groups: Vec<Node>,
    pub maximized: Option<u64>,
    pub visible: Vec<(u64, Rect)>,
}

impl Splits {
    fn group(&self, id: u64) -> Option<&Node> {
        self.groups.iter().find(|n| n.contains(id))
    }
    pub fn grouped(&self, id: u64) -> bool {
        self.group(id).is_some()
    }
    pub fn next(&self, id: u64) -> Option<u64> {
        let mut ids = vec![];
        self.group(id)?.ids(&mut ids);
        Some(ids[(ids.iter().position(|&p| p == id)? + 1) % ids.len()])
    }
    pub fn join(&mut self, id: u64, new: u64, axis: Axis) {
        if id == new || self.grouped(new) {
            return;
        }
        self.maximized = None;
        if !self.groups.iter_mut().any(|n| n.split(id, new, axis)) {
            let mut root = Node::Pane(id);
            root.split(id, new, axis);
            self.groups.push(root);
        }
    }
    pub fn retain(&mut self, keep: impl Fn(u64) -> bool) {
        self.groups
            .retain_mut(|n| n.retain(&keep) && matches!(n, Node::Pair { .. }));
        if self.maximized.is_some_and(|p| !self.grouped(p)) {
            self.maximized = None;
        }
        self.visible.retain(|(id, _)| keep(*id));
    }
    pub fn layout(&mut self, ui: &Ui, id: u64, rect: Rect, light: bool) -> bool {
        self.visible.clear();
        if let Some(root) = self.groups.iter_mut().find(|n| n.contains(id)) {
            let min = root.minimum();
            if self.maximized != Some(id) && rect.width() >= min.x && rect.height() >= min.y {
                root.layout(
                    ui,
                    rect,
                    ui.scope_id().with("divider"),
                    &mut self.visible,
                    light,
                );
            } else {
                self.visible.push((id, rect));
            }
            true
        } else {
            self.visible.push((id, rect));
            false
        }
    }
}
