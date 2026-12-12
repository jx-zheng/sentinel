use crate::config::PanelsConfig;
use ratatui::layout::{Constraint, Direction, Layout, Rect};

#[derive(Debug, Clone, Default)]
pub struct DashboardLayout {
    pub header: Rect,
    pub footer: Rect,
    pub system: Option<Rect>,
    pub network_access: Option<Rect>,
    pub storage: Option<Rect>,
    pub ai_quotas: Option<Rect>,
    pub services_periph: Option<Rect>,
}

/// Compute a non-overlapping responsive layout based on terminal size and enabled panels.
/// Priority order when space is constrained:
/// 1. CPU / temp / memory (`system`)
/// 2. Network & access (`network_access`)
/// 3. Storage (`storage`)
/// 4. AI quotas (`ai_quotas`)
/// 5. Services & peripherals (`services_periph`)
pub fn compute_layout(area: Rect, panels: &PanelsConfig) -> DashboardLayout {
    let mut out = DashboardLayout::default();
    if area.width < 20 || area.height < 6 {
        return out;
    }

    let header_h = if area.width >= 80 { 2 } else { 3 };
    let footer_h = 1;
    let body_h = area.height.saturating_sub(header_h + footer_h);
    if body_h < 3 {
        out.header = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
        out.footer = Rect::new(
            area.x,
            area.y + area.height.saturating_sub(1),
            area.width,
            1,
        );
        return out;
    }

    let root = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_h),
            Constraint::Min(1),
            Constraint::Length(footer_h),
        ])
        .split(area);
    out.header = root[0];
    let body = root[1];
    out.footer = root[2];

    let show_net_acc = panels.network || panels.access;
    let show_svc_periph = panels.services || panels.peripherals;

    if area.width >= 120 && body.height >= 20 {
        // Wide 2-column layout
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(body);

        // Left column: System (top), Storage (bottom)
        let left_chunks = match (panels.system, panels.storage) {
            (true, true) => Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
                .split(cols[0]),
            (true, false) => Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(100)])
                .split(cols[0]),
            (false, true) => Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(100)])
                .split(cols[0]),
            (false, false) => std::rc::Rc::new([Rect::default()]),
        };
        let mut li = 0;
        if panels.system {
            out.system = Some(left_chunks[li]);
            li += 1;
        }
        if panels.storage {
            out.storage = Some(left_chunks[li]);
        }

        // Right column: Network & Access, AI Quotas, Services & Peripherals
        let mut right_constraints = Vec::new();
        if show_net_acc {
            right_constraints.push(Constraint::Percentage(34));
        }
        if panels.ai_quotas {
            right_constraints.push(Constraint::Percentage(34));
        }
        if show_svc_periph {
            right_constraints.push(Constraint::Percentage(32));
        }
        if !right_constraints.is_empty() {
            let right_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints(right_constraints)
                .split(cols[1]);
            let mut ri = 0;
            if show_net_acc {
                out.network_access = Some(right_chunks[ri]);
                ri += 1;
            }
            if panels.ai_quotas {
                out.ai_quotas = Some(right_chunks[ri]);
                ri += 1;
            }
            if show_svc_periph {
                out.services_periph = Some(right_chunks[ri]);
            }
        }
    } else if area.width >= 80 && body.height >= 16 {
        // Medium 80x24+ 2-row x 2-col layout (plus optional bottom row if tall enough)
        let rows = if body.height >= 20 && (panels.ai_quotas || show_svc_periph) {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Percentage(42),
                    Constraint::Percentage(30),
                    Constraint::Percentage(28),
                ])
                .split(body)
        } else {
            Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
                .split(body)
        };

        let top_cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(54), Constraint::Percentage(46)])
            .split(rows[0]);
        if panels.system {
            out.system = Some(top_cols[0]);
        }
        if show_net_acc {
            out.network_access = Some(top_cols[1]);
        }

        if rows.len() == 3 {
            let mid_cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(rows[1]);
            if panels.storage {
                out.storage = Some(mid_cols[0]);
            }
            if panels.ai_quotas {
                out.ai_quotas = Some(mid_cols[1]);
            }
            if show_svc_periph {
                out.services_periph = Some(rows[2]);
            }
        } else {
            let bot_cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
                .split(rows[1]);
            if panels.storage {
                out.storage = Some(bot_cols[0]);
            }
            if panels.ai_quotas {
                out.ai_quotas = Some(bot_cols[1]);
            }
        }
    } else {
        // Narrow or tiny terminal: stack in strict priority order, dropping lower-priority panels if height < threshold
        let mut items: Vec<(usize, u16)> = Vec::new();
        if panels.system {
            items.push((0, 7));
        }
        if show_net_acc && body.height >= 11 {
            items.push((1, 5));
        }
        if panels.storage && body.height >= 16 {
            items.push((2, 4));
        }
        if panels.ai_quotas && body.height >= 21 {
            items.push((3, 5));
        }
        if show_svc_periph && body.height >= 27 {
            items.push((4, 4));
        }
        if items.is_empty() && panels.system {
            items.push((0, body.height));
        }

        let constraints: Vec<Constraint> = items
            .iter()
            .enumerate()
            .map(|(i, (_, min_h))| {
                if i + 1 == items.len() {
                    Constraint::Min(*min_h)
                } else {
                    Constraint::Length(*min_h)
                }
            })
            .collect();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(body);

        for ((id, _), rect) in items.into_iter().zip(chunks.iter().copied()) {
            match id {
                0 => out.system = Some(rect),
                1 => out.network_access = Some(rect),
                2 => out.storage = Some(rect),
                3 => out.ai_quotas = Some(rect),
                4 => out.services_periph = Some(rect),
                _ => {}
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects_overlap(a: Rect, b: Rect) -> bool {
        a.x < b.x + b.width && a.x + a.width > b.x && a.y < b.y + b.height && a.y + a.height > b.y
    }

    #[test]
    fn layout_never_overlaps_across_sizes() {
        let panels = PanelsConfig::default();
        for (w, h) in [(160, 45), (100, 30), (80, 24), (60, 18), (40, 12)] {
            let area = Rect::new(0, 0, w, h);
            let l = compute_layout(area, &panels);
            let mut active = vec![l.header, l.footer];
            for r in [
                l.system,
                l.network_access,
                l.storage,
                l.ai_quotas,
                l.services_periph,
            ]
            .into_iter()
            .flatten()
            {
                assert!(r.x + r.width <= w, "width overflow at {}x{}", w, h);
                assert!(r.y + r.height <= h, "height overflow at {}x{}", w, h);
                active.push(r);
            }
            for i in 0..active.len() {
                for j in (i + 1)..active.len() {
                    assert!(
                        !rects_overlap(active[i], active[j]),
                        "overlap at {}x{}: {:?} vs {:?}",
                        w,
                        h,
                        active[i],
                        active[j]
                    );
                }
            }
        }
    }
}
