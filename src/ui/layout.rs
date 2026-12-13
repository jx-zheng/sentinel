use crate::config::PanelsConfig;
use ratatui::layout::{Constraint, Direction, Layout, Rect};

#[derive(Debug, Clone, Default)]
pub struct DashboardLayout {
    pub header: Rect,
    pub footer: Rect,
    pub system: Option<Rect>,
    /// Dedicated Processes panel in extra-wide mode (`>= 180` cols).
    pub processes: Option<Rect>,
    /// Combined Network & Access panel (`< 180` cols).
    pub network_access: Option<Rect>,
    /// Dedicated Network panel in extra-wide mode (`>= 180` cols).
    pub network: Option<Rect>,
    /// Dedicated Access panel in extra-wide mode (`>= 180` cols).
    pub access: Option<Rect>,
    pub storage: Option<Rect>,
    pub ai_quotas: Option<Rect>,
    /// Combined Services & Peripherals panel (`< 180` cols).
    pub services_periph: Option<Rect>,
    /// Dedicated Services panel in extra-wide mode (`>= 180` cols).
    pub services: Option<Rect>,
    /// Dedicated Peripherals panel in extra-wide mode (`>= 180` cols).
    pub peripherals: Option<Rect>,
}

/// Split `area` vertically according to `(id, percentage)` for active items.
fn split_vertical_weighted(area: Rect, items: &[(usize, u16)]) -> Vec<(usize, Rect)> {
    if items.is_empty() {
        return Vec::new();
    }
    let total: u16 = items.iter().map(|(_, p)| *p).sum::<u16>().max(1);
    let constraints: Vec<Constraint> = items
        .iter()
        .map(|(_, p)| Constraint::Percentage((*p as u32 * 100 / total as u32) as u16))
        .collect();
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints(constraints)
        .split(area);
    items
        .iter()
        .zip(chunks.iter().copied())
        .map(|((id, _), r)| (*id, r))
        .collect()
}

/// Compute a non-overlapping 4-tier responsive layout based on terminal size and enabled panels:
/// - Extra-wide (`>= 180` cols, `body_h >= 24`): 3-column layout with dedicated Processes, Network, Access, Services, Peripherals
/// - Wide (`120..179` cols, `body_h >= 20`): 2-column layout
/// - Medium (`80..119` cols, `body_h >= 16`): compact 2-column grid (`80x24`+)
/// - Narrow / Tiny (`< 80` cols or `< 16` body height): stacked in strict priority order:
///   1. CPU / temp / memory (`system`)
///   2. Network & access (`network_access`)
///   3. Storage (`storage`)
///   4. AI quotas (`ai_quotas`)
///   5. Services & peripherals (`services_periph`)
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

    if area.width >= 180 && body.height >= 24 {
        // Extra-wide 3-column layout (36% / 32% / 32%)
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Percentage(36),
                Constraint::Percentage(32),
                Constraint::Percentage(32),
            ])
            .split(body);

        // Col 1: System + Processes
        if panels.system {
            let mut c1 = vec![(0usize, 48u16), (1usize, 52u16)];
            if body.height < 30 {
                c1[0].1 = 52;
                c1[1].1 = 48;
            }
            for (id, r) in split_vertical_weighted(cols[0], &c1) {
                match id {
                    0 => out.system = Some(r),
                    1 => out.processes = Some(r),
                    _ => {}
                }
            }
        }

        // Col 2: Network + Access + Storage
        let mut c2 = Vec::new();
        if panels.network {
            c2.push((0usize, 40u16));
        }
        if panels.access {
            c2.push((1usize, 25u16));
        }
        if panels.storage {
            c2.push((2usize, 35u16));
        }
        for (id, r) in split_vertical_weighted(cols[1], &c2) {
            match id {
                0 => out.network = Some(r),
                1 => out.access = Some(r),
                2 => out.storage = Some(r),
                _ => {}
            }
        }

        // Col 3: AI Quotas + Services + Peripherals
        let mut c3 = Vec::new();
        if panels.ai_quotas {
            c3.push((0usize, 42u16));
        }
        if panels.services {
            c3.push((1usize, 32u16));
        }
        if panels.peripherals {
            c3.push((2usize, 26u16));
        }
        for (id, r) in split_vertical_weighted(cols[2], &c3) {
            match id {
                0 => out.ai_quotas = Some(r),
                1 => out.services = Some(r),
                2 => out.peripherals = Some(r),
                _ => {}
            }
        }
    } else if area.width >= 120 && body.height >= 20 {
        // Wide 2-column layout
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(body);

        let mut left_items = Vec::new();
        if panels.system {
            left_items.push((0usize, 62u16));
        }
        if panels.storage {
            left_items.push((1usize, 38u16));
        }
        for (id, r) in split_vertical_weighted(cols[0], &left_items) {
            match id {
                0 => out.system = Some(r),
                1 => out.storage = Some(r),
                _ => {}
            }
        }

        let mut right_items = Vec::new();
        if show_net_acc {
            right_items.push((0usize, 28u16));
        }
        if panels.ai_quotas {
            right_items.push((1usize, 38u16));
        }
        if show_svc_periph {
            right_items.push((2usize, 34u16));
        }
        for (id, r) in split_vertical_weighted(cols[1], &right_items) {
            match id {
                0 => out.network_access = Some(r),
                1 => out.ai_quotas = Some(r),
                2 => out.services_periph = Some(r),
                _ => {}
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
        // Narrow or tiny terminal: stack in strict priority order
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
        for (w, h) in [
            (300, 80),
            (200, 60),
            (160, 45),
            (120, 36),
            (100, 30),
            (80, 24),
            (60, 18),
            (40, 12),
        ] {
            let area = Rect::new(0, 0, w, h);
            let l = compute_layout(area, &panels);
            let mut active = vec![l.header, l.footer];
            for r in [
                l.system,
                l.processes,
                l.network_access,
                l.network,
                l.access,
                l.storage,
                l.ai_quotas,
                l.services_periph,
                l.services,
                l.peripherals,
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

    #[test]
    fn extra_wide_uses_three_columns_and_full_width() {
        let panels = PanelsConfig::default();
        for (w, h) in [(200, 60), (300, 80)] {
            let l = compute_layout(Rect::new(0, 0, w, h), &panels);
            assert!(l.processes.is_some());
            assert!(l.network.is_some());
            assert!(l.access.is_some());
            assert!(l.services.is_some());
            assert!(l.peripherals.is_some());
            assert!(l.network_access.is_none());
            assert!(l.services_periph.is_none());

            let right_edge = l.peripherals.unwrap().x + l.peripherals.unwrap().width;
            assert_eq!(right_edge, w);
        }
    }
}
