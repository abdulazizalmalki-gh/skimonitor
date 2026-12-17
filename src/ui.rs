use crate::model::{fmt_bps, fmt_bytes, fmt_bytes_kb, fmt_bytesps, fmt_uptime, Host, HostState};
use crate::theme::Theme;
use crate::widgets::{gauge, spark_cells_abs, sparkline};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;

pub const MAX_HOSTS: usize = 8;
/// columns on screen; past MAX_COLS hosts, a column stacks up to MAX_ROWS cards
pub const MAX_COLS: usize = 4;
pub const MAX_ROWS: usize = 2;

const CORE_LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Rows (stacked cards) per column for `n` hosts. Up to MAX_COLS hosts, each
/// host owns a column; beyond that the app's split bookkeeping (`rows`) decides
/// which column got split, and this repairs it into a shape that holds exactly
/// `n` cards (each column 1..=MAX_ROWS, at most MAX_COLS columns).
pub fn layout_rows(n: usize, rows: &[usize]) -> Vec<usize> {
    if n == 0 {
        return vec![1];
    }
    if n <= MAX_COLS {
        return vec![1; n];
    }
    let mut out: Vec<usize> = (0..MAX_COLS)
        .map(|i| rows.get(i).copied().unwrap_or(1).clamp(1, MAX_ROWS))
        .collect();
    let mut sum: usize = out.iter().sum();
    while sum < n {
        match out.iter_mut().find(|r| **r < MAX_ROWS) {
            Some(r) => {
                *r += 1;
                sum += 1;
            }
            None => break,
        }
    }
    let mut i = out.len();
    while sum > n && i > 0 {
        i -= 1;
        while out[i] > 1 && sum > n {
            out[i] -= 1;
            sum -= 1;
        }
    }
    out
}

/// Geometry of one host card after layout: used for mouse-scroll hit testing.
#[derive(Clone, Copy)]
pub struct CardGeom {
    pub x0: u16,
    pub x1: u16,
    pub y0: u16,
    pub y1: u16,
}

/// Draws the full screen. `scrolls[i]` = desired top line of card i;
/// returns (per-card max scroll, per-card geometry) so the app can clamp
/// stored offsets and hit-test wheel events.
pub fn draw(
    f: &mut Frame,
    hosts: &[Host],
    rows: &[usize],
    sel: usize,
    interval_s: u64,
    input: &Option<String>,
    help: bool,
    pending: usize,
    paused: bool,
    note: &Option<String>,
    scrolls: &[usize],
    web: bool,
    theme: &Theme,
) -> (Vec<usize>, Vec<CardGeom>) {
    let area = f.area();
    // pinned schemes paint their own background; midnight leaves the
    // terminal/page default untouched
    if theme.bg != Color::Reset {
        f.render_widget(Block::default().style(Style::default().bg(theme.bg)), area);
    }
    let idle_fg = if theme.bg == Color::Reset { Color::Reset } else { theme.text };
    let chunks = Layout::vertical([
        Constraint::Length(1),                                   // header
        Constraint::Min(14),                                     // host cards
        Constraint::Length(if input.is_some() { 2 } else { 1 }), // status/input
    ])
    .split(area);

    // ---- header ----
    let mut head: Vec<Span> = vec![
        Span::styled(
            " skimonitor ",
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("v{} ", env!("CARGO_PKG_VERSION")),
            Style::default().fg(theme.muted),
        ),
        Span::styled(
            format!("stream {}s · {} host(s) ", interval_s, hosts.len()),
            Style::default().fg(theme.text),
        ),
    ];
    for (i, h) in hosts.iter().enumerate().take(MAX_HOSTS) {
        let dot = match h.state {
            HostState::Ok => "●",
            HostState::Connecting => "◐",
            HostState::Error => "▲",
        };
        let dotc = match h.state {
            HostState::Ok => theme.heat_lo,
            HostState::Connecting => theme.heat_mid,
            HostState::Error => theme.heat_hi,
        };
        let active = i == sel;
        let st = if active {
            Style::default()
                .fg(theme.on_accent)
                .bg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(idle_fg)
        };
        head.push(Span::styled(" ", st));
        head.push(Span::styled(
            dot.to_string(),
            if active {
                st
            } else {
                Style::default().fg(dotc)
            },
        ));
        // label budget shrinks as the grid fills so the header (chip + dots +
        // key hint) still fits 150 cols at the full 8-host grid
        let lbl: String = h
            .label
            .chars()
            .take(if hosts.len() > MAX_HOSTS - 2 {
                6
            } else if hosts.len() > MAX_COLS {
                8
            } else {
                14
            })
            .collect();
        head.push(Span::styled(format!("{lbl} "), st));
    }
    // the browser has no quit key: stopping a server is the operator's job
    let hint = match (hosts.len() < MAX_HOSTS, web) {
        (false, false) => "  [x]drop [r]restart [?]help [q]quit",
        (false, true) => "  [x]drop [r]restart [?]help",
        (true, false) => "  [a]add [x]drop [r]restart [p]pause [?]help [q]quit",
        (true, true) => "  [a]add [x]drop [r]restart [p]pause [?]help",
    };
    head.push(Span::styled(hint, Style::default().fg(theme.muted)));
    f.render_widget(Paragraph::new(Line::from(head)), chunks[0]);

    // ---- host cards, side by side, always visible. Past MAX_COLS hosts a
    // column holds two cards, the new one stacked under the highlighted card.
    let plan = layout_rows(hosts.len(), rows);
    let cols = Layout::horizontal(vec![Constraint::Fill(1); plan.len()]).split(chunks[1]);
    let mut maxscrolls = vec![0usize; hosts.len()];
    let mut geoms: Vec<CardGeom> = vec![
        CardGeom {
            x0: 0,
            x1: 0,
            y0: 0,
            y1: 0,
        };
        hosts.len()
    ];
    if hosts.is_empty() {
        f.render_widget(
            Paragraph::new(Span::styled(
                format!(" no hosts — press [a] to add one (max {MAX_HOSTS})"),
                Style::default().fg(theme.muted),
            )),
            cols[0],
        );
    }
    let mut i = 0usize;
    for (c, &r) in plan.iter().enumerate() {
        let panes = Layout::vertical(vec![Constraint::Fill(1); r]).split(cols[c]);
        for pane in panes.iter().take(r) {
            if i >= hosts.len() {
                break;
            }
            geoms[i] = CardGeom {
                x0: pane.x,
                x1: pane.x + pane.width.saturating_sub(1),
                y0: pane.y,
                y1: pane.y + pane.height.saturating_sub(1),
            };
            let sc = scrolls.get(i).copied().unwrap_or(0);
            maxscrolls[i] = draw_host_card(f, *pane, &hosts[i], i == sel, sc, theme);
            i += 1;
        }
    }

    // ---- status / input line ----
    let demo_mode = hosts.iter().any(|h| h.as_demo);
    if let Some(buf) = input {
        let line = Line::from(vec![
            Span::styled(
                " add host(s): ",
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled(buf.clone(), Style::default().fg(theme.input)),
            Span::styled("█", Style::default().fg(theme.accent)),
            Span::styled(
                "   Enter=commit · Esc=cancel   (user@host, alias, or ip; space/comma separated)",
                Style::default().fg(theme.muted),
            ),
        ]);
        f.render_widget(Paragraph::new(line), chunks[2]);
    } else {
        let mut spans = vec![
            Span::styled(
                format!(" pending:{} ", pending),
                Style::default().fg(theme.muted),
            ),
            Span::styled(
                if demo_mode {
                    "DEMO REPLAY — invented hosts, fabricated numbers, no ssh"
                } else {
                    "auth: keys on this machine (ssh BatchMode, never prompts)"
                },
                Style::default().fg(if demo_mode {
                    theme.heat_mid
                } else {
                    theme.muted
                }),
            ),
        ];
        spans.push(Span::styled(
            format!("  theme:{} [t/T]", theme.name),
            Style::default().fg(theme.muted),
        ));
        if paused {
            spans.push(Span::styled(
                "  ⏸ PAUSED [p]",
                Style::default()
                    .fg(theme.heat_mid)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if let Some(n) = note {
            spans.push(Span::styled(
                format!("  ⚠ {n}"),
                Style::default().fg(theme.heat_hi).add_modifier(Modifier::BOLD),
            ));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), chunks[2]);
    }

    if help {
        draw_help(f, area, web, theme);
    }
    (maxscrolls, geoms)
}

/// Render one host card with per-card vertical scrolling; returns the max
/// valid scroll (line overflow) for this card at the current height.
fn draw_host_card(f: &mut Frame, area: Rect, h: &Host, active: bool, scroll: usize, theme: &Theme) -> usize {
    let inner_w = area.width.saturating_sub(2) as usize;
    let inner_h = area.height.saturating_sub(2) as usize;

    let name = h
        .probe
        .as_ref()
        .map(|p| p.hostname.clone())
        .unwrap_or_else(|| h.label.clone());
    let src_tag = if crate::ssh::is_local(&h.target) {
        "local"
    } else if h.as_demo {
        "demo"
    } else if h.as_root {
        "ssh:root"
    } else {
        "ssh"
    };

    let mut lines: Vec<Line> = Vec::new();

    match (&h.metrics, &h.probe) {
        (Some(m), Some(p)) => {
            let fresh = h
                .last_ok
                .map(|t| format!("{}s ago", t.elapsed().map(|d| d.as_secs()).unwrap_or(0)))
                .unwrap_or_else(|| "-".into());
            lines.push(Line::from(fit(
                vec![
                    Span::styled(format!("{} ", h.target), Style::default().fg(theme.text)),
                    Span::styled(
                        format!(
                            "up {} · {} · load {:.1}/{:.1} ",
                            fmt_uptime(p.uptime_s),
                            fresh,
                            m.load1,
                            m.load5
                        ),
                        Style::default().fg(theme.muted),
                    ),
                ],
                inner_w,
            )));

            // ---- CPU: one gauge + live sparkline ----
            let bar_w = inner_w.saturating_sub(18).clamp(6, 18);
            let (sp, _) = sparkline(
                &h.hist_cpu.iter().cloned().collect::<Vec<f64>>(),
                inner_w.saturating_sub(bar_w + 12).max(4),
                theme.accent,
            );
            let mut l = gauge(
                Some("cpu"),
                m.cpu_pct,
                100.0,
                bar_w,
                "%",
                theme.heat(m.cpu_pct),
                None,
                theme,
            );
            l.push(Span::raw(" "));
            l.extend(sp);
            lines.push(Line::from(fit(l, inner_w)));

            // per-core: one block char per logical CPU; HT siblings (same
            // physical core_id) stay glued, 2-col gap between cores. GHz tail
            // on the right; what no longer fits is marked "…".
            if !m.per_core.is_empty() {
                let mut spans = vec![Span::styled("core ", Style::default().fg(theme.muted))];
                let tail = if m.per_core.iter().any(|c| c.mhz > 0) { 14 } else { 2 };
                let budget = inner_w.saturating_sub(6 + tail);
                let mut used = 0usize;
                let mut prev_core: Option<u64> = None;
                let mut dropped = false;
                for c in &m.per_core {
                    let gap = match prev_core {
                        None => 0usize,
                        Some(pc) => {
                            if pc == c.core && c.core != u64::MAX {
                                0 // HT sibling: glued to its twin
                            } else {
                                2 // new physical core
                            }
                        }
                    };
                    if used + gap + 1 > budget {
                        dropped = true;
                        break;
                    }
                    if gap > 0 {
                        spans.push(Span::styled(" ".repeat(gap), Style::default().fg(theme.muted)));
                        used += gap;
                    }
                    let lvl = (c.pct / 100.0 * 7.0).round().clamp(0.0, 7.0) as usize;
                    spans.push(Span::styled(
                        CORE_LEVELS[lvl].to_string(),
                        Style::default().fg(theme.heat(c.pct)),
                    ));
                    used += 1;
                    prev_core = Some(c.core);
                }
                if dropped {
                    spans.push(Span::styled("…", Style::default().fg(theme.muted)));
                }
                let mhzs: Vec<f64> = m
                    .per_core
                    .iter()
                    .map(|c| c.mhz as f64)
                    .filter(|x| *x > 0.0)
                    .collect();
                if !mhzs.is_empty() {
                    let lo = mhzs.iter().fold(f64::MAX, |a, b| a.min(*b));
                    let hi = mhzs.iter().fold(0.0f64, |a, b| a.max(*b));
                    spans.push(Span::styled(
                        format!(" {:.1}–{:.1}GHz", lo / 1000.0, hi / 1000.0),
                        Style::default().fg(theme.muted),
                    ));
                }
                lines.push(Line::from(fit(spans, inner_w)));
            }

            // temps: one compact line
            let mut tline = vec![Span::styled("temp ", Style::default().fg(theme.muted))];
            if let Some(t) = m.cpu_temp {
                tline.push(Span::styled(
                    format!("{:.0}°C ", t),
                    Style::default().fg(theme.heat_temp(t)),
                ));
            } else {
                tline.push(Span::styled("cpu n/a ", Style::default().fg(theme.muted)));
            }
            if let Some(nv) = p.temp.nvme_c {
                tline.push(Span::styled(
                    format!("nvme {:.0}° ", nv),
                    Style::default().fg(theme.heat_temp(nv)),
                ));
            }
            for s in p
                .temp
                .sensors
                .iter()
                .filter(|s| s.label != "Package id 0")
                .take(8)
            {
                tline.push(Span::styled(
                    format!("{}:{:.0}° ", s.label.replace("Core ", "c"), s.c),
                    Style::default().fg(theme.heat_temp(s.c)),
                ));
            }
            lines.push(Line::from(fit(tline, inner_w)));

            // ---- MEMORY: full-width segmented bar (htop-like, not a pie) ----
            let total = m.mem_total.max(1) as f64;
            let used = m.mem_used as f64;
            let cache = (m.mem_cache as f64 - m.mem_sreclaim as f64).clamp(0.0, total);
            let free = (total - used - cache).max(0.0);
            lines.push(Line::from(""));
            let mut hdr = vec![Span::styled(
                "mem ",
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            )];
            hdr.push(Span::styled(
                format!(
                    "{:.0}% used · {} total",
                    used / total * 100.0,
                    fmt_bytes_kb(m.mem_total)
                ),
                Style::default().fg(theme.text),
            ));
            lines.push(Line::from(fit(hdr, inner_w)));
            lines.push(Line::from(fit(
                stacked_bar(
                    inner_w,
                    &[
                        (used, theme.heat_hi, "used"),
                        (cache, theme.mem_cache, "cache"),
                        (free, theme.mem_free, "free"),
                    ],
                    total,
                ),
                inner_w,
            )));
            lines.push(Line::from(fit(
                vec![
                    seg_label(theme.heat_hi, "used", fmt_bytes_kb(m.mem_used)),
                    seg_label(
                        theme.mem_cache,
                        "cache",
                        fmt_bytes_kb(cache as u64),
                    ),
                    seg_label(theme.mem_free_lbl, "free", fmt_bytes_kb(free as u64)),
                ],
                inner_w,
            )));
            if m.swap_total > 0 {
                let sw_total = m.swap_total.max(1) as f64;
                let sw_used = m.swap_used as f64;
                let mut l = stacked_bar(
                    inner_w.saturating_sub(30).clamp(6, 24),
                    &[
                        (sw_used, theme.info, "swap"),
                        (sw_total - sw_used, theme.mem_free, ""),
                    ],
                    sw_total,
                );
                l.push(Span::styled(
                    format!(
                        " swap {} / {} ({:.0}%)",
                        fmt_bytes_kb(m.swap_used),
                        fmt_bytes_kb(m.swap_total),
                        sw_used / sw_total * 100.0
                    ),
                    Style::default().fg(theme.muted),
                ));
                lines.push(Line::from(fit(l, inner_w)));
            }
            // live memory-used % trend
            {
                let mut l = vec![Span::styled("trend ", Style::default().fg(theme.muted))];
                let (sp, _) = sparkline(
                    &h.hist_mem.iter().cloned().collect::<Vec<f64>>(),
                    inner_w.saturating_sub(6).max(4),
                    theme.heat(used / total * 100.0),
                );
                l.extend(sp);
                lines.push(Line::from(fit(l, inner_w)));
            }

            // ---- DISK: real mounts, then ZFS truth ----
            // df -T on ZFS lies: mounts report pool avail with near-zero used.
            // Non-zfs mounts keep the 2-row treatment; zfs gets a pool row
            // (real device %) + rows for datasets with a quota/refquota/volsize
            // — the limits Proxmox actually enforces (subvols, VM disks).
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "disk",
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            )));
            let plain: Vec<&crate::model::DiskStat> =
                m.disks.iter().filter(|d| d.fs != "zfs").collect();
            if m.disks.is_empty() && m.zpools.is_empty() {
                lines.push(Line::from(Span::styled(
                    " none",
                    Style::default().fg(theme.muted),
                )));
            }
            for d in plain.iter().take(6) {
                let bar_w = inner_w.saturating_sub(34).clamp(6, 16);
                let dev: String = short_dev(&d.device).chars().take(10).collect();
                let mut l = vec![Span::styled(
                    format!("{dev:<10} "),
                    Style::default().fg(theme.text),
                )];
                l.extend(gauge(
                    None,
                    d.pct,
                    100.0,
                    bar_w,
                    "%",
                    theme.heat(d.pct),
                    Some(format!("{:.0}%", d.pct)),
                    theme,
                ));
                let mp: String = d.mount.chars().take(14).collect();
                l.push(Span::styled(
                    format!(" {mp}"),
                    Style::default().fg(theme.accent),
                ));
                // size right-aligned to the panel edge: numbers line up, no huge gap
                let size_s = format!("{}/{}", fmt_bytes(d.used), fmt_bytes(d.size));
                let pre: usize = l.iter().map(|s| s.content.chars().count()).sum();
                let pad = inner_w
                    .saturating_sub(pre + size_s.chars().count())
                    .clamp(1, 60);
                l.push(Span::styled(" ".repeat(pad), Style::default()));
                l.push(Span::styled(size_s, Style::default().fg(theme.heat(d.pct))));
                lines.push(Line::from(fit(l, inner_w)));
                lines.push(Line::from(fit(
                    vec![Span::styled(
                        format!(
                            "  {} · R {} · W {}",
                            d.fs,
                            fmt_bytesps(d.read_bps),
                            fmt_bytesps(d.write_bps)
                        ),
                        Style::default().fg(theme.muted),
                    )],
                    inner_w,
                )));
            }
            if !m.zpools.is_empty() {
                for z in m.zpools.iter().take(2) {
                    let bar_w = inner_w.saturating_sub(30).clamp(6, 16);
                    let label: String =
                        format!("zpool {}", z.name).chars().take(13).collect();
                    let mut l = vec![Span::styled(
                        format!("{:<14}", label),
                        Style::default()
                            .fg(theme.text)
                            .add_modifier(Modifier::BOLD),
                    )];
                    l.extend(gauge(
                        None,
                        z.pct,
                        100.0,
                        bar_w,
                        "%",
                        theme.heat(z.pct),
                        Some(format!("{:.0}%", z.pct)),
                        theme,
                    ));
                    let size_s = format!(
                        "{}/{} · {} free",
                        fmt_bytes(z.alloc),
                        fmt_bytes(z.size),
                        fmt_bytes(z.free)
                    );
                    let pre: usize = l.iter().map(|s| s.content.chars().count()).sum();
                    let pad = inner_w
                        .saturating_sub(pre + size_s.chars().count())
                        .clamp(1, 60);
                    l.push(Span::styled(" ".repeat(pad), Style::default()));
                    l.push(Span::styled(
                        size_s,
                        Style::default().fg(if z.state == "ONLINE" {
                            theme.heat(z.pct)
                        } else {
                            theme.heat_hi
                        }),
                    ));
                    lines.push(Line::from(fit(l, inner_w)));
                    if z.state != "ONLINE" {
                        lines.push(Line::from(fit(
                            vec![Span::styled(
                                format!("  ⚠ pool state: {}", z.state),
                                Style::default().fg(theme.heat_hi).add_modifier(Modifier::BOLD),
                            )],
                            inner_w,
                        )));
                    }
                }
                // capped datasets: the limits Proxmox actually enforces
                let capped: Vec<&crate::model::DatasetStat> =
                    m.datasets.iter().filter(|d| d.cap > 0).take(8).collect();
                for d in capped {
                    let short: String = d
                        .name
                        .rsplit('/')
                        .next()
                        .unwrap_or(&d.name)
                        .to_string()
                        .replace("-disk-0", "")
                        .replace("-disk-", ":")
                        .chars()
                        .take(15)
                        .collect();
                    let tag = if d.vtype == "volume" { "vol" } else { "sub" };
                    let size_s = format!("{}/{}", fmt_bytes(d.used), fmt_bytes(d.cap));
                    let lbl_w = 21usize;
                    let bar_w = inner_w
                        .saturating_sub(lbl_w + size_s.chars().count() + 6)
                        .clamp(4, 12);
                    let mut l = vec![Span::styled(
                        format!("{:<1$}", format!("[{tag}] {short}"), lbl_w),
                        Style::default().fg(theme.text),
                    )];
                    l.extend(gauge(
                        None,
                        d.pct,
                        100.0,
                        bar_w,
                        "%",
                        theme.heat(d.pct),
                        Some(format!("{:.0}%", d.pct)),
                        theme,
                    ));
                    l.push(Span::styled(
                        format!(" {size_s}"),
                        Style::default().fg(theme.heat(d.pct)),
                    ));
                    lines.push(Line::from(fit(l, inner_w)));
                }
                let uncapped = m.datasets.iter().filter(|d| d.cap == 0).count();
                if uncapped > 0 {
                    lines.push(Line::from(fit(
                        vec![Span::styled(
                            format!("  +{} datasets w/o own limit (pool-shared)", uncapped),
                            Style::default().fg(theme.muted),
                        )],
                        inner_w,
                    )));
                }
            } else if m.disks.iter().any(|d| d.fs == "zfs") {
                lines.push(Line::from(fit(
                    vec![Span::styled(
                        "  zfs: pool stats n/a (zpool list needs root)",
                        Style::default().fg(theme.muted),
                    )],
                    inner_w,
                )));
            }

            // ---- NET ----
            lines.push(Line::from(Span::styled(
                "net ",
                Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
            )));
            if m.nets.is_empty() {
                lines.push(Line::from(Span::styled(
                    " none",
                    Style::default().fg(theme.muted),
                )));
            }
            for n in m.nets.iter().take(2) {
                let mut spans = Vec::new();
                let label = if n.speed_mbps > 0 {
                    format!("{}@{} ", n.name, n.speed_mbps)
                } else {
                    format!("{} ", n.name)
                };
                spans.push(Span::styled(
                    label,
                    Style::default().fg(if n.state == "up" { theme.text } else { theme.heat_hi }),
                ));
                spans.push(Span::styled(
                    format!("↓{} ↑{} ", fmt_bps(n.rx_bps), fmt_bps(n.tx_bps)),
                    Style::default().fg(theme.info),
                ));
                let used_cols = spans
                    .iter()
                    .map(|s| s.content.chars().count())
                    .sum::<usize>();
                let (sp, _) = sparkline(
                    &h.hist_rx.iter().cloned().collect::<Vec<f64>>(),
                    inner_w.saturating_sub(used_cols).max(4),
                    theme.info,
                );
                spans.extend(sp);
                lines.push(Line::from(fit(spans, inner_w)));
            }

            // ---- GPU: every card, every compute proc. Nothing is dropped for
            // lack of vertical room anymore — the card scrolls (↕ in its title).
            if !m.gpus.is_empty() {
                lines.push(Line::from(Span::styled(
                    "gpu ",
                    Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
                )));
                for g in m.gpus.iter().take(4) {
                    let short_name: String = g
                        .name
                        .replace("NVIDIA GeForce ", "")
                        .replace("NVIDIA ", "")
                        .chars()
                        .take(16)
                        .collect();
                    // Header row: identity + env readouts that have no bar
                    // of their own (temp/fan). Wattage lives on its own bar.
                    let mut hl = vec![
                        Span::styled(
                            format!("G{} ", g.idx),
                            Style::default().fg(theme.accent),
                        ),
                        Span::styled(short_name.clone(), Style::default().fg(theme.text)),
                    ];
                    if g.mem_total_mb == 0 {
                        // PCI-presence-only card: nothing to meter
                        hl.push(Span::styled(
                            " · PCI presence only, no metrics",
                            Style::default().fg(theme.muted),
                        ));
                        lines.push(Line::from(fit(hl, inner_w)));
                    } else {
                        if let Some(t) = g.temp_c {
                            hl.push(Span::styled(
                                format!(" · {:.0}°C", t),
                                Style::default().fg(theme.heat_temp(t)),
                            ));
                        }
                        if let Some(f) = g.fan_pct {
                            hl.push(Span::styled(
                                format!(" · fan {:.0}%", f),
                                Style::default().fg(theme.muted),
                            ));
                        }
                        lines.push(Line::from(fit(hl, inner_w)));

                        // ---- compute / VRAM / power: three level bars on ONE
                        // shared grid, stacked directly on top of each other.
                        // Each row = label | bar-with-embedded-trend | value,
                        // all three with the SAME widths, so every bar starts
                        // and ends at exactly the same cells. The trend lives
                        // INSIDE the bar: braille history punched as dark dots
                        // over the bright fill and mid-grey dots over the dark
                        // track — level and history in one glanceable cell run.
                        let vt = g.mem_total_mb.max(1) as f64;
                        let vu = g.mem_used_mb as f64;
                        let up = g.util.clamp(0.0, 100.0);
                        let track = theme.bar_track;
                        let dot_off = theme.dot_track;
                        // power as % of the card's cap: the only scale that is
                        // comparable between cards of different TDPs
                        let pwr = match (g.power_w, g.power_cap_w) {
                            (Some(p), Some(c)) if c > 0.0 => {
                                Some((p, c, (p / c * 100.0).clamp(0.0, 100.0)))
                            }
                            _ => None,
                        };
                        let val_cmp = format!("{:.0}%", up);
                        let val_mem = format!("{:.1}/{:.1}Gi", vu / 1024.0, vt / 1024.0);
                        let val_pwr = match g.power_w {
                            Some(p) => match g.power_cap_w {
                                Some(c) if c > 0.0 => format!("{:.0}/{}W", p, c as u64),
                                _ => format!("{:.0}W", p),
                            },
                            None => String::new(),
                        };
                        let lbl_w = 4usize; // "cmp " / "mem " / "pwr "
                        let val_w = [val_cmp.as_str(), val_mem.as_str(), val_pwr.as_str()]
                            .iter()
                            .map(|s| s.chars().count())
                            .max()
                            .unwrap_or(6)
                            .max(6);
                        // the bar owns the whole run between label and value
                        // (trend lives inside it now, no separate trend column)
                        let bar_w = inner_w.saturating_sub(lbl_w + val_w + 2).max(8);
                        let hist = |pool: &Vec<(u64, std::collections::VecDeque<f64>)>| -> Vec<f64> {
                            pool.iter()
                                .find(|(i, _)| *i == g.idx)
                                .map(|(_, dq)| dq.iter().cloned().collect())
                                .unwrap_or_default()
                        };
                        lines.push(Line::from(fit(
                            gpu_metric_row(
                                "cmp",
                                up,
                                theme.heat_bright(up),
                                &hist(&h.hist_gpu_util),
                                bar_w,
                                &val_cmp,
                                val_w,
                                theme.heat_bright(up),
                                track,
                                dot_off,
                                theme,
                            ),
                            inner_w,
                        )));
                        lines.push(Line::from(fit(
                            gpu_metric_row(
                                "mem",
                                vu / vt * 100.0,
                                theme.vram,
                                &hist(&h.hist_gpu_vram),
                                bar_w,
                                &val_mem,
                                val_w,
                                theme.text,
                                track,
                                dot_off,
                                theme,
                            ),
                            inner_w,
                        )));
                        // power row collapses when the vendor reports no watts
                        // (e.g. AMD sysfs) — absent metric, absent row
                        if g.power_w.is_some() {
                            let p_pct = match &pwr {
                                Some((_, _, pct)) => *pct,
                                None => 0.0,
                            };
                            lines.push(Line::from(fit(
                                gpu_metric_row(
                                    "pwr",
                                    p_pct,
                                    theme.heat_bright(p_pct),
                                    &hist(&h.hist_gpu_pow),
                                    bar_w,
                                    &val_pwr,
                                    val_w,
                                    theme.text,
                                    track,
                                    dot_off,
                                    theme,
                                ),
                                inner_w,
                            )));
                        }
                    }
                    // compute processes: full cmd, wrapped to width, with the
                    // inference readout (tok/s & co) after the bars and before
                    // each command, itself wrapped to the card width
                    if g.procs.is_empty() {
                        lines.push(Line::from(Span::styled(
                            "  no compute procs",
                            Style::default().fg(theme.muted),
                        )));
                    } else {
                        let head_w = 19usize; // "{:>5}MB {:<10} "
                        let cmd_w = inner_w.saturating_sub(head_w).max(8);
                        let cap_show = 16usize;
                        for pr in g.procs.iter().take(cap_show) {
                            if let Some(ei) = &pr.engine {
                                for l in engine_lines(ei, head_w, inner_w, theme) {
                                    lines.push(l);
                                }
                            }
                            let ws = wrap_cmd(&pr.name, cmd_w);
                            let usr: String = pr.user.chars().take(10).collect();
                            let head = format!("{:>5}MB {:<10} ", pr.mem_mb, usr);
                            for (li, chunk) in ws.iter().enumerate() {
                                emit_proc(&mut lines, &head, li == 0, chunk, inner_w, head_w, theme);
                            }
                        }
                        if g.procs.len() > cap_show {
                            lines.push(Line::from(Span::styled(
                                format!("  … {} more", g.procs.len() - cap_show),
                                Style::default().fg(theme.muted),
                            )));
                        }
                    }
                }
            }
        }
        (None, Some(p)) => {
            lines.push(Line::from(Span::styled(
                format!("{} · {}", p.arch, p.kernel),
                Style::default().fg(theme.text),
            )));
            lines.push(Line::from(Span::styled(
                "streaming… first rates need two frames",
                Style::default().fg(theme.muted),
            )));
        }
        (None, None) | (Some(_), None) => {
            let msg = match h.state {
                HostState::Error => format!(
                    "⚠ {} ({} fails, reconnecting…)",
                    h.last_error.clone().unwrap_or_default(),
                    h.consecutive_errors
                ),
                _ => "connecting / streaming…".into(),
            };
            lines.push(Line::from(Span::styled(
                format!(" {}", msg),
                Style::default().fg(if h.state == HostState::Error {
                    theme.heat_hi
                } else {
                    theme.heat_mid
                }),
            )));
        }
    }

    // ---- scrollable render ----
    let overflow = lines.len().saturating_sub(inner_h);
    let eff_scroll = scroll.min(overflow);
    let title_str = if inner_w > 30 {
        format!(" {name} · {src_tag} ")
    } else {
        format!(" {name} ")
    };
    let title_str = if overflow > 0 {
        let lo = eff_scroll + 1;
        let hi = (eff_scroll + inner_h).min(lines.len());
        format!("{title_str}↕{lo}-{hi}/{} ", lines.len())
    } else {
        title_str
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(if active { theme.accent } else { theme.muted }))
        .title(Span::styled(
            title_str,
            Style::default()
                .fg(if active { theme.accent } else { theme.title })
                .add_modifier(Modifier::BOLD),
        ));
    f.render_widget(block, area);

    let inner = Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    };
    let para = Paragraph::new(lines).scroll((eff_scroll as u16, 0));
    f.render_widget(para, inner);
    overflow
}

/// One segmented full-width bar: proportional colored blocks, no gaps, no
/// rainbow legend — each segment length *is* the share of `total`.
fn stacked_bar(w: usize, parts: &[(f64, Color, &str)], total: f64) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut assigned = 0usize;
    let n = parts.len();
    for (i, (v, col, _label)) in parts.iter().enumerate() {
        let seg = if i == n - 1 {
            w.saturating_sub(assigned)
        } else {
            let raw = (v / total.max(f64::EPSILON)) * w as f64;
            let c = (raw.round() as usize).min(w.saturating_sub(assigned));
            assigned += c;
            c
        };
        if seg > 0 {
            spans.push(Span::styled("█".repeat(seg), Style::default().fg(*col)));
        }
    }
    spans
}

/// One GPU metric row on the shared bar grid: 4-cell label, the level bar
/// with its trend embedded cell-by-cell (dark braille dots over the fill,
/// mid-grey dots over the empty track), then the value padded to the common
/// width. All three GPU bars use this so they line up cell-for-cell.
fn gpu_metric_row(
    label: &str,
    pct: f64,
    fill_col: Color,
    hist: &[f64],
    bar_w: usize,
    value: &str,
    val_w: usize,
    val_col: Color,
    track: Color,
    dot_off: Color,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(
        format!("{:<4}", label),
        Style::default().fg(theme.muted),
    )];
    let trend = spark_cells_abs(hist, bar_w);
    let tc: Vec<char> = trend.chars().collect();
    let filled = (pct.clamp(0.0, 100.0) / 100.0 * bar_w as f64).round() as usize;
    for i in 0..bar_w {
        let ch = tc.get(i).copied().unwrap_or(' ');
        let style = if i < filled {
            Style::default().fg(theme.dot_fill).bg(fill_col)
        } else {
            Style::default().fg(dot_off).bg(track)
        };
        spans.push(Span::styled(ch.to_string(), style));
    }
    spans.push(Span::raw(" "));
    spans.push(Span::styled(
        format!("{:>val_w$}", value),
        Style::default().fg(val_col),
    ));
    spans
}

fn seg_label(col: Color, name: &str, value: String) -> Span<'static> {
    Span::styled(format!("■ {name} {value}   "), Style::default().fg(col))
}

/// one wrapped line of a GPU compute process: header (mem/user) on first line,
/// indent on continuation lines, command text as given
fn emit_proc(
    lines: &mut Vec<Line>,
    head: &str,
    first: bool,
    text: &str,
    inner_w: usize,
    head_w: usize,
    theme: &Theme,
) {
    let mut spans = if first {
        let mb_end = head.find("MB").map(|i| i + 2).unwrap_or(0);
        vec![
            Span::styled(
                head[..mb_end].to_string(),
                Style::default().fg(theme.proc_mem),
            ),
            Span::styled(head[mb_end..].to_string(), Style::default().fg(theme.muted)),
        ]
    } else {
        vec![Span::styled(
            " ".repeat(head_w),
            Style::default().fg(theme.muted),
        )]
    };
    spans.push(Span::styled(text.to_string(), Style::default().fg(theme.text)));
    lines.push(Line::from(fit(spans, inner_w)));
}

/// the inference readout under a GPU process's command: engine kind + port,
/// model, live decode/prefill tok/s, draft accept, cache hit, KV usage,
/// context, queue. Missing metrics are simply absent — never a fake zero.
/// When the engine is idle, avg/last numbers replace the live ones marked ~.
/// Wraps at segment boundaries to the card width (never silently truncates):
/// the first line carries the "· " marker, continuation lines align under it.
fn engine_lines(
    e: &crate::model::EngineInfo,
    head_w: usize,
    inner_w: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    // (separator, body, style) segments; the first segment's separator is unused
    let mut segs: Vec<(&'static str, String, Style)> = Vec::new();
    let kind_col = if e.note.is_some() { theme.heat_mid } else { theme.accent };
    let mut label = format!("{} :{}", e.kind, e.port);
    if e.hint {
        label.push_str(" (hint)");
    }
    segs.push(("", label, Style::default().fg(kind_col)));
    if let Some(m) = &e.model {
        segs.push((
            " ",
            crate::engine::short_model(m),
            Style::default().fg(theme.text),
        ));
    }
    let mut tok: Vec<String> = Vec::new();
    let mut idled = false;
    if let Some(d) = e.decode_tok_s.filter(|x| *x > 0.0) {
        tok.push(format!("dec {:.0}t/s", d));
    } else if let Some(d) = e.decode_avg {
        tok.push(format!("~dec {:.0}t/s", d));
        idled = true;
    }
    if let Some(p) = e.prefill_tok_s.filter(|x| *x > 0.0) {
        tok.push(format!("pre {:.0}t/s", p));
    } else if let Some(p) = e.prefill_avg {
        tok.push(format!("~pre {:.0}t/s", p));
        idled = true;
    }
    let tok_col = if idled { theme.muted } else { theme.bright_lo };
    for t in tok.iter() {
        segs.push((" · ", t.clone(), Style::default().fg(tok_col)));
    }
    if let Some(a) = e.draft_accept_pct {
        segs.push((
            " · ",
            format!("draft {:.0}%", a),
            Style::default().fg(theme.heat_bright(a)),
        ));
    }
    if let Some(h) = e.hit_pct {
        segs.push((
            " · ",
            format!("hit {:.0}%", h),
            Style::default().fg(theme.heat_bright(h)),
        ));
    }
    if let Some(k) = e.kv_pct {
        segs.push((
            " · ",
            format!("kv {:.0}%", k),
            Style::default().fg(if k > 85.0 { theme.bright_hi } else { theme.text }),
        ));
    }
    if let Some(c) = e.ctx_tokens {
        segs.push((
            " · ",
            format!("ctx {}", fmt_tok(c)),
            Style::default().fg(theme.muted),
        ));
    }
    let rq: Option<String> = match (e.running, e.queued) {
        (Some(r), Some(q)) if r + q > 0.0 => Some(format!("{r:.0}run+{q:.0}q")),
        (Some(r), _) if r > 0.0 => Some(format!("{r:.0}run")),
        (_, Some(q)) if q > 0.0 => Some(format!("{q:.0}q")),
        _ => None,
    };
    if let Some(s) = rq {
        segs.push((" · ", s, Style::default().fg(theme.bright_mid)));
    }
    if let Some(n) = &e.note {
        segs.push((" · ", n.clone(), Style::default().fg(theme.heat_mid)));
    }
    if tok.is_empty() && e.note.is_none() && e.draft_accept_pct.is_none() {
        segs.push((
            " · ",
            "no live numbers".into(),
            Style::default().fg(theme.muted),
        ));
    }
    // greedy wrap: a segment that no longer fits starts a continuation line
    // aligned under the marker's text; the separator it would have led with
    // is dropped. Single segments wider than the line fall through to fit().
    let marker_w = head_w + 2; // indent + "· "
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut cur: Vec<Span<'static>> = vec![Span::styled(
        " ".repeat(head_w) + "· ",
        Style::default().fg(theme.muted),
    )];
    let mut cur_w = marker_w;
    for (i, (sep, body, style)) in segs.into_iter().enumerate() {
        let sep = if i == 0 { "" } else { sep };
        let add = sep.chars().count() + body.chars().count();
        if cur_w > marker_w && cur_w + add > inner_w {
            out.push(Line::from(fit(std::mem::take(&mut cur), inner_w)));
            cur = vec![Span::styled(" ".repeat(marker_w), Style::default())];
            cur_w = marker_w;
            cur_w += body.chars().count();
            cur.push(Span::styled(body, style));
        } else {
            cur.push(Span::styled(format!("{sep}{body}"), style));
            cur_w += add;
        }
    }
    out.push(Line::from(fit(cur, inner_w)));
    out
}

/// token count compactly: 262144 -> 262k, 1.5e6 -> 1.5M
fn fmt_tok(x: f64) -> String {
    if x >= 1_000_000.0 {
        format!("{:.1}M", x / 1_000_000.0)
    } else if x >= 1_000.0 {
        format!("{:.0}k", x / 1_000.0)
    } else {
        format!("{:.0}", x)
    }
}

/// word-wrap a full command line to `w` cells; long tokens break at '/' first,
/// then hard-split. Always returns >=1 line.
fn wrap_cmd(name: &str, w: usize) -> Vec<String> {
    let w = w.max(8);
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    let mut flush = |out: &mut Vec<String>, s: &mut String| {
        if !s.is_empty() {
            out.push(std::mem::take(s));
        }
    };
    for word in name.split_whitespace() {
        if word.chars().count() > w {
            flush(&mut out, &mut line);
            let mut cur = String::new();
            for seg in word.split_inclusive('/') {
                if seg.chars().count() > w {
                    flush(&mut out, &mut cur);
                    for part in seg.chars().collect::<Vec<char>>().chunks(w) {
                        out.push(part.iter().collect::<String>());
                    }
                    continue;
                }
                if cur.chars().count() + seg.chars().count() > w && !cur.is_empty() {
                    flush(&mut out, &mut cur);
                }
                cur.push_str(seg);
            }
            flush(&mut out, &mut cur);
        } else if line.is_empty() {
            line = word.to_string();
        } else if line.chars().count() + 1 + word.chars().count() <= w {
            line.push(' ');
            line.push_str(word);
        } else {
            flush(&mut out, &mut line);
            line = word.to_string();
        }
    }
    flush(&mut out, &mut line);
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

fn draw_help(f: &mut Frame, area: Rect, web: bool, theme: &Theme) {
    let w = 74u16.min(area.width.saturating_sub(4));
    let h = 30u16.min(area.height.saturating_sub(2));
    let x = area.x + (area.width.saturating_sub(w)) / 2;
    let y = area.y + (area.height.saturating_sub(h)) / 2;
    let rect = Rect::new(x, y, w, h);
    let text = vec![
        Line::from(Span::styled(
            "skimonitor — up to 8 hosts, all live on one screen",
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled("", Style::default().fg(theme.text))),
        Line::from(Span::styled(" a        add host (user@host, ssh alias, IP; space/comma)", Style::default().fg(theme.text))),
        Line::from(Span::styled("          past 4 hosts, the highlighted card splits in two and", Style::default().fg(theme.text))),
        Line::from(Span::styled("          the new host takes the lower half", Style::default().fg(theme.text))),
        Line::from(Span::styled(" ←→/Tab   cycle focus (highlight)  1..8  select card", Style::default().fg(theme.text))),
        Line::from(Span::styled(" x/Del    drop focused card        r    restart all streams", Style::default().fg(theme.text))),
        Line::from(Span::styled(" +/-      stream interval 1..60s   p    pause / resume", Style::default().fg(theme.text))),
        Line::from(Span::styled(" ↑↓/PgUp/PgDn   scroll focused card (↕ lines in its title)", Style::default().fg(theme.text))),
        Line::from(Span::styled(" Home/End jump to top / bottom of the focused card", Style::default().fg(theme.text))),
        Line::from(Span::styled(" wheel    scroll the card under the mouse (if reported)", Style::default().fg(theme.text))),
        Line::from(Span::styled(" t/T      color scheme: next / previous (choice is saved)", Style::default().fg(theme.text))),
        Line::from(Span::styled(
            if web {
                " ? this help        Esc close help"
            } else {
                " ? this help        q / Ctrl-C quit"
            },
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled("", Style::default().fg(theme.text))),
        Line::from(Span::styled(
            " mem bar:  used / cache (reclaimable) / free — colors follow scheme.",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            " gpu bars:   cmp=compute · mem=vram · pwr=watts of cap.",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "             dots inside the bar = recent trend (fill and track).",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            " zfs:  pool row = real device use (df lies on ZFS); sub/vol rows",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "       show quota/refquota/volsize — the limits Proxmox enforces.",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled("", Style::default().fg(theme.text))),
        Line::from(Span::styled(
            " schemes (10):  t/T switches, saved across restarts",
            Style::default().fg(theme.accent).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            "   dark     midnight · slate · forest",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "   light    paper · sand · sky",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "   pastel   cotton · dusk",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            "   contrast hc-dark · hc-light",
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            format!("   current: {}", theme.name),
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(
            " Auth: system `ssh` BatchMode — keys/agent/config of this box.",
            Style::default().fg(theme.text),
        )),
    ];
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(text).block(
            Block::default()
                .borders(Borders::ALL)
                .style(Style::default().bg(theme.bg))
                .border_style(Style::default().fg(theme.accent))
                .title(Span::styled(
                    " help ",
                    Style::default().fg(if theme.bg == Color::Reset { Color::Reset } else { theme.title }),
                )),
        ),
        rect,
    );
}

/// Truncate a span list to `w` display columns (overflow would clobber borders).
fn fit(spans: Vec<Span<'static>>, w: usize) -> Vec<Span<'static>> {
    let mut used = 0usize;
    let mut out: Vec<Span> = Vec::new();
    for s in spans {
        let len = s.content.chars().count();
        if used + len <= w {
            used += len;
            out.push(s);
        } else {
            let take = w.saturating_sub(used);
            if take > 0 {
                let cut: String = s.content.chars().take(take).collect();
                out.push(Span::styled(cut, s.style));
            }
            break;
        }
    }
    out
}

fn short_dev(d: &str) -> String {
    d.rsplit('/').next().unwrap_or(d).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_rows_gives_each_of_the_first_hosts_a_column() {
        assert_eq!(layout_rows(0, &[]), vec![1]);
        assert_eq!(layout_rows(1, &[]), vec![1]);
        assert_eq!(layout_rows(4, &[1, 1, 1, 1]), vec![1, 1, 1, 1]);
    }

    #[test]
    fn layout_rows_stacks_past_four_hosts() {
        assert_eq!(layout_rows(5, &[1, 1, 1, 1]), vec![2, 1, 1, 1]);
        assert_eq!(layout_rows(6, &[2, 1, 1, 1]), vec![2, 2, 1, 1]);
        assert_eq!(layout_rows(8, &[1, 1, 1, 1]), vec![2, 2, 2, 2]);
    }

    #[test]
    fn layout_rows_repairs_inconsistent_bookkeeping() {
        // stale rows that no longer add up must still place exactly n cards
        assert_eq!(layout_rows(8, &[1]), vec![2, 2, 2, 2]);
        assert_eq!(layout_rows(5, &[2, 2]), vec![2, 1, 1, 1]);
        assert_eq!(layout_rows(6, &[0, 9, 1]), vec![2, 2, 1, 1]);
    }

    #[test]
    fn max_hosts_fits_four_columns_of_two() {
        assert_eq!(MAX_HOSTS, MAX_COLS * MAX_ROWS);
    }

    #[test]
    fn full_grid_header_fits_150_columns() {
        use ratatui::{backend::TestBackend, Terminal};
        let hosts: Vec<Host> = (1..=MAX_HOSTS)
            .map(|i| Host::new(&format!("host-{i}.example")))
            .collect();
        let rows = vec![MAX_ROWS; MAX_COLS];
        let mut term = Terminal::new(TestBackend::new(150, 46)).expect("test backend");
        term.draw(|f| {
            draw(
                f,
                &hosts,
                &rows,
                0,
                1,
                &None,
                false,
                0,
                false,
                &None,
                &[],
                false,
                &crate::theme::THEMES[0],
            );
        })
        .expect("draw");
        let buf = term.backend().buffer();
        let row: String = (0..150).map(|x| buf[(x, 0)].symbol()).collect();
        // the quit hint is the rightmost header span: if it survives, nothing
        // clipped; the last host's label proves all 8 chips rendered
        assert!(row.contains("[q]quit"), "header clipped: {row}");
        assert!(row.contains("host-8"), "last host chip missing: {row}");
    }
}
