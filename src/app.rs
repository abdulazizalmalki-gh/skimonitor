//! Application state and key handling, independent of where the screen goes
//! and where the keys come from: the terminal front end (`tui.rs`) and the web
//! front end (`server.rs`) drive this same state machine.

use crate::model::{derive, Host, HostState, Probe};
use crate::ssh::{spawn_stream, Sample};
use crate::ui::{page_count, CardGeom, MAX_COLS, MAX_HOSTS};
use crossterm::event::{KeyCode, KeyModifiers};
use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::mpsc::{self, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

/// One stream's supervision state
pub struct Stream {
    epoch: u64,
    pid: Option<u32>,
    /// last time a good frame arrived
    last_frame: Instant,
    /// Some(t) = respawn attempt at t
    restart_at: Option<Instant>,
    /// seconds to wait before next reconnect (doubles, capped)
    backoff: u64,
    /// attempt the connection as root@host (auth-denied fallback)
    use_root: bool,
}

impl Stream {
    fn new() -> Self {
        Self {
            epoch: 0,
            pid: None,
            last_frame: Instant::now(),
            restart_at: None,
            backoff: 3,
            use_root: false,
        }
    }
}

pub struct App {
    pub hosts: Vec<Host>,
    pub sel: usize,
    pub interval: u64,
    /// true = hosts are fed by the built-in demo replay, no ssh at all
    pub demo: bool,
    pub paused: bool,
    pub help: bool,
    pub input: Option<String>,
    pub note: Option<String>,
    pub rx: mpsc::Receiver<Sample>,
    pub tx: mpsc::Sender<Sample>,
    streams: HashMap<String, Stream>,
    /// (target, epoch) of streams we still accept samples from
    active: HashSet<(String, u64)>,
    /// pid receivers not yet drained into streams
    pidrx: HashMap<String, mpsc::Receiver<u32>>,
    pub quit: bool,
    /// per-card vertical scroll offset (lines)
    pub scrolls: Vec<usize>,
    /// screen being shown: hosts are paged MAX_COLS at a time
    pub page: usize,
    /// per-card max scroll from last draw (line overflow)
    pub card_max: Vec<usize>,
    /// per-card rect from last draw (wheel hit-test)
    pub card_geoms: Vec<CardGeom>,
    /// screens rendered so far (the web front end stamps frames with it)
    pub seq: u64,
    /// active color scheme (index into theme::THEMES)
    pub theme_idx: usize,
    /// write the choice to ~/.config/skimonitor/theme (off in tests)
    pub persist_theme: bool,
}

fn ssh_dest(target: &str, use_root: bool) -> String {
    if crate::ssh::is_local(target) || target.contains('@') {
        return target.to_string();
    }
    if use_root {
        format!("root@{target}")
    } else {
        target.to_string()
    }
}

fn kill_pid(pid: u32) {
    let _ = Command::new("kill")
        .arg("-TERM")
        .arg(pid.to_string())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

impl App {
    pub fn new(targets: &[String], interval: u64, demo: bool) -> Self {
        let (tx, rx) = mpsc::channel();
        let mut app = Self {
            hosts: Vec::new(),
            sel: 0,
            interval,
            demo,
            paused: false,
            help: false,
            input: None,
            note: None,
            rx,
            tx,
            streams: HashMap::new(),
            active: HashSet::new(),
            pidrx: HashMap::new(),
            quit: false,
            scrolls: Vec::new(),
            page: 0,
            card_max: Vec::new(),
            card_geoms: Vec::new(),
            seq: 0,
            theme_idx: crate::theme::load(),
            persist_theme: true,
        };
        for t in targets {
            app.add_target(t);
        }
        if demo {
            // fake hosts feed the same channel real streams would use; mark
            // their (target, epoch 0) active so samples apply without spawning ssh
            for h in app.hosts.iter_mut() {
                h.as_demo = true;
            }
            let ts: Vec<String> = app.hosts.iter().map(|h| h.target.clone()).collect();
            for t in ts {
                if let Some(st) = app.streams.get_mut(&t) {
                    st.last_frame = Instant::now();
                    app.active.insert((t.clone(), st.epoch));
                }
            }
        }
        app.sel = 0;
        app
    }

    pub fn theme(&self) -> &'static crate::theme::Theme {
        &crate::theme::THEMES[self.theme_idx]
    }

    pub fn set_theme(&mut self, idx: usize) {
        self.theme_idx = idx % crate::theme::THEMES.len();
        if self.persist_theme {
            crate::theme::save(self.theme_idx);
        }
    }

    pub fn set_theme_by_name(&mut self, name: &str) -> bool {
        match crate::theme::by_name(name) {
            Some(i) => {
                self.set_theme(i);
                true
            }
            None => false,
        }
    }

    pub fn add_target(&mut self, target: &str) {
        let target = target.trim().to_string();
        if target.is_empty() || self.hosts.iter().any(|h| h.target == target) {
            return;
        }
        // An option-shaped string is never a host: the ssh argv puts "--" ahead
        // of the target, but the add prompt and the web endpoint both accept
        // free text, so refuse it here too instead of handing it to ssh.
        if target.starts_with('-') {
            self.note = Some(format!("'{target}' looks like an option, not a host"));
            return;
        }
        if target.chars().any(|c| c.is_control() || c.is_whitespace()) {
            self.note = Some("a host cannot contain spaces or control characters".into());
            return;
        }
        if self.hosts.len() >= MAX_HOSTS {
            self.note = Some(format!("max {MAX_HOSTS} hosts — drop one with [x] first"));
            return;
        }
        self.note = None;
        self.scrolls.resize(self.hosts.len(), 0);
        self.hosts.push(Host::new(&target));
        self.scrolls.push(0);
        self.streams.insert(target.clone(), Stream::new());
        if !self.demo {
            self.spawn(target);
        }
        self.sel = self.hosts.len() - 1;
        self.follow_sel(); // a host past MAX_COLS lands on the next screen
    }

    /// screens needed for the current host list
    pub fn pages(&self) -> usize {
        page_count(self.hosts.len())
    }

    /// show screen `p` (clamped); focus moves onto the newly shown screen
    pub fn set_page(&mut self, p: usize) {
        self.page = p.min(self.pages() - 1);
        if self.hosts.is_empty() {
            return;
        }
        let start = self.page * MAX_COLS;
        let end = (start + MAX_COLS).min(self.hosts.len());
        if self.sel < start || self.sel >= end {
            self.sel = start;
        }
    }

    /// flip one screen left (-1) / right (+1), wrapping at the ends
    pub fn flip_page(&mut self, delta: isize) {
        let n = self.pages() as isize;
        if n <= 1 {
            return;
        }
        let p = (self.page as isize + delta).rem_euclid(n) as usize;
        self.set_page(p);
    }

    /// keep the visible screen on the card that has focus
    pub fn follow_sel(&mut self) {
        self.page = (self.sel / MAX_COLS).min(self.pages() - 1);
    }

    /// (re)spawn the stream for a target
    fn spawn(&mut self, target: String) {
        let st = match self.streams.get_mut(&target) {
            Some(s) => s,
            None => return,
        };
        st.epoch += 1;
        st.restart_at = None;
        let dest = ssh_dest(&target, st.use_root);
        self.active.insert((target.clone(), st.epoch));
        let (h, prx) = spawn_stream(
            target.clone(),
            dest,
            self.interval,
            self.tx.clone(),
            st.epoch,
        );
        drop(h); // detached; feeds the channel until death
        self.pidrx.insert(target.clone(), prx);
        st.last_frame = Instant::now();
        if let Some(h) = self.hosts.iter_mut().find(|h| h.target == target) {
            h.as_root = st.use_root && !crate::ssh::is_local(&target);
        }
    }

    /// kill the current stream and mark for restart (backoff reset)
    fn restart(&mut self, target: &str, immediately: bool) {
        if let Some(st) = self.streams.get_mut(target) {
            self.active.remove(&(target.to_string(), st.epoch));
            if let Some(pid) = st.pid.take() {
                kill_pid(pid);
            }
            st.backoff = 3;
            st.restart_at = Some(if immediately {
                Instant::now()
            } else {
                Instant::now() + Duration::from_millis(300)
            });
        }
    }

    pub fn restart_all(&mut self) {
        let ts: Vec<String> = self.hosts.iter().map(|h| h.target.clone()).collect();
        for t in ts {
            self.restart(&t, true);
        }
    }

    pub fn remove_selected(&mut self) {
        if self.hosts.is_empty() {
            return;
        }
        let t = self.hosts[self.sel].target.clone();
        if let Some(st) = self.streams.remove(&t) {
            self.active.remove(&(t.clone(), st.epoch));
            if let Some(pid) = st.pid {
                kill_pid(pid);
            }
        }
        self.pidrx.remove(&t);
        let idx = self.sel;
        self.hosts.remove(idx);
        self.scrolls.remove(idx);
        self.scrolls.truncate(self.hosts.len());
        self.card_max.truncate(self.hosts.len());
        self.card_geoms.truncate(self.hosts.len());
        if self.sel >= self.hosts.len() {
            self.sel = self.hosts.len().saturating_sub(1);
        }
        if self.page >= self.pages() {
            self.page = self.pages() - 1;
        }
        self.follow_sel();
    }

    /// scroll card `i` by `delta` lines (clamped; max from last draw)
    pub fn scroll_card(&mut self, i: usize, delta: isize) {
        if i >= self.hosts.len() {
            return;
        }
        let max = self.card_max.get(i).copied().unwrap_or(0);
        if self.scrolls.len() <= i {
            self.scrolls.resize(i + 1, 0);
        }
        let cur = self.scrolls[i] as isize;
        self.scrolls[i] = (cur + delta).clamp(0, max as isize) as usize;
    }

    /// jump card `i` to top (false) / bottom (true)
    pub fn scroll_edge(&mut self, i: usize, bottom: bool) {
        if i >= self.hosts.len() {
            return;
        }
        let max = self.card_max.get(i).copied().unwrap_or(0);
        if self.scrolls.len() <= i {
            self.scrolls.resize(i + 1, 0);
        }
        self.scrolls[i] = if bottom { max } else { 0 };
    }

    /// which card contains viewport (x, y)?
    pub fn card_at(&self, x: u16, y: u16) -> Option<usize> {
        self.card_geoms
            .iter()
            .position(|g| x >= g.x0 && x <= g.x1 && y >= g.y0 && y <= g.y1)
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.paused == paused {
            return;
        }
        self.paused = paused;
        let targets: Vec<String> = self.hosts.iter().map(|h| h.target.clone()).collect();
        for t in targets {
            if let Some(st) = self.streams.get_mut(&t) {
                if paused {
                    self.active.remove(&(t.clone(), st.epoch));
                    if let Some(pid) = st.pid.take() {
                        kill_pid(pid);
                    }
                    st.restart_at = None;
                } else {
                    st.backoff = 3;
                    st.restart_at = Some(Instant::now());
                }
            }
        }
    }

    pub fn set_interval(&mut self, secs: u64) {
        let ni = secs.clamp(1, 60);
        if ni != self.interval {
            self.interval = ni;
            self.restart_all();
        }
    }

    pub fn drain_samples(&mut self) {
        loop {
            match self.rx.try_recv() {
                Ok(sample) => self.apply_sample(sample),
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }
        // collect worker pids
        let mut ready = Vec::new();
        for (t, prx) in self.pidrx.iter_mut() {
            if let Ok(pid) = prx.try_recv() {
                ready.push((t.clone(), pid));
            }
        }
        for (t, pid) in ready {
            match self.streams.get_mut(&t) {
                Some(st) => st.pid = Some(pid),
                None => kill_pid(pid), // stream gone already
            }
            self.pidrx.remove(&t);
        }
    }

    fn apply_sample(&mut self, s: Sample) {
        let idx = match self.hosts.iter().position(|h| h.target == s.target) {
            Some(i) => i,
            None => return,
        };
        let key = (s.target.clone(), s.epoch);
        if !self.active.contains(&key) {
            return; // stale stream incarnation
        }
        let h = &mut self.hosts[idx];
        match s.result {
            Ok(probe) => {
                if let Some(st) = self.streams.get_mut(&s.target) {
                    st.last_frame = Instant::now();
                    st.backoff = 3;
                }
                apply_probe(h, probe);
                h.state = HostState::Ok;
                h.last_error = None;
                h.consecutive_errors = 0;
                h.probing = false;
                h.last_ok = Some(SystemTime::now());
            }
            Err(err) => {
                h.state = HostState::Error;
                h.last_error = Some(err.clone());
                h.consecutive_errors += 1;
                // stream died — schedule reconnect unless host was removed
                self.active.remove(&key);
                if let Some(st) = self.streams.get_mut(&s.target) {
                    st.pid = None;
                    let auth_denied = err.to_lowercase().contains("permission denied")
                        || err.to_lowercase().contains("auth failed");
                    let user_pinned = s.target.contains('@') || crate::ssh::is_local(&s.target);
                    if auth_denied && !user_pinned && !st.use_root {
                        // current user refused — retry immediately as root
                        st.use_root = true;
                        st.backoff = 3;
                        st.restart_at = Some(Instant::now());
                    } else {
                        st.restart_at = Some(Instant::now() + Duration::from_secs(st.backoff));
                        st.backoff = (st.backoff * 2).min(30);
                    }
                }
            }
        }
    }

    /// supervision: restart dead streams + watchdog stale ones
    pub fn tick(&mut self) {
        if self.paused || self.demo {
            return;
        }
        let now = Instant::now();
        let stale_after = Duration::from_secs(self.interval * 4 + 6);
        let mut to_restart: Vec<String> = Vec::new();
        let mut to_watchdog: Vec<String> = Vec::new();
        for (t, st) in self.streams.iter() {
            if !self.hosts.iter().any(|h| h.target == *t) {
                continue;
            }
            if self.active.contains(&(t.clone(), st.epoch)) {
                if st.restart_at.is_none() && now.duration_since(st.last_frame) > stale_after {
                    to_watchdog.push(t.clone());
                }
            } else if let Some(at) = st.restart_at {
                if now >= at {
                    to_restart.push(t.clone());
                }
            }
        }
        for t in to_watchdog {
            // kill the wedged ssh, then respawn
            if let Some(st) = self.streams.get_mut(&t) {
                self.active.remove(&(t.clone(), st.epoch));
                if let Some(pid) = st.pid.take() {
                    kill_pid(pid);
                }
                st.restart_at = Some(Instant::now());
                st.backoff = 3;
            }
        }
        for t in to_restart {
            self.spawn(t);
        }
    }

    pub fn pending(&self) -> usize {
        self.hosts
            .iter()
            .filter(|h| h.metrics.is_none() && h.state != HostState::Error)
            .count()
    }

    /// one-line summary for the web front end's startup log
    pub fn describe_targets(&self) -> String {
        let ts: Vec<&str> = self.hosts.iter().map(|h| h.target.as_str()).collect();
        format!("{} host(s): {}", ts.len(), ts.join(" "))
    }

    /// kill every live stream (used when the front end exits)
    pub fn kill_streams(&mut self) {
        let targets: Vec<String> = self.hosts.iter().map(|h| h.target.clone()).collect();
        for t in targets {
            if let Some(st) = self.streams.get_mut(&t) {
                if let Some(pid) = st.pid.take() {
                    kill_pid(pid);
                }
            }
        }
    }
}

fn apply_probe(h: &mut Host, probe: Probe) {
    // engine payloads arrive on the probe's ~6s refresh frames only; parse and
    // cache them here, then attach by pid onto every derived frame
    crate::engine::update(&mut h.engines, &probe);
    if let Some(prev) = &h.probe {
        let dt = h.last_at.map(|t| t.elapsed().as_secs_f64()).unwrap_or(0.0);
        if dt > 0.3 {
            let mut m = derive(&probe, prev, dt);
            crate::engine::attach(&mut m, &h.engines);
            let rx = m.nets.iter().map(|n| n.rx_bps / 8.0).fold(0.0f64, f64::max);
            let mem_pct = if m.mem_total > 0 {
                m.mem_used as f64 / m.mem_total as f64 * 100.0
            } else {
                0.0
            };
            h.push_hist(m.cpu_pct, rx, mem_pct);
            // per-card histories so every GPU bar (vram / compute / power)
            // gets its own trend on the same scale
            for g in &m.gpus {
                let gp = if g.mem_total_mb > 0 {
                    g.mem_used_mb as f64 / g.mem_total_mb as f64 * 100.0
                } else {
                    0.0
                };
                h.push_hist_gpu_vram(g.idx, gp);
                h.push_hist_gpu_util(g.idx, g.util.clamp(0.0, 100.0));
                // power as % of the card's cap; unscaled watts would make the
                // trend non-comparable between cards
                let pp = match (g.power_w, g.power_cap_w) {
                    (Some(p), Some(c)) if c > 0.0 => (p / c * 100.0).clamp(0.0, 100.0),
                    _ => 0.0,
                };
                h.push_hist_gpu_pow(g.idx, pp);
            }
            h.metrics = Some(m);
        }
    }
    h.last_at = Some(Instant::now());
    h.probe = Some(probe);
}

pub fn handle_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    if mods.contains(KeyModifiers::CONTROL) && matches!(code, KeyCode::Char('c')) {
        app.quit = true;
        return;
    }
    if app.input.is_some() {
        let buf = app.input.as_mut().unwrap();
        match code {
            KeyCode::Esc => app.input = None,
            KeyCode::Enter => {
                let raw = buf.clone();
                app.input = None;
                for t in raw.split([',', ' ', ';', '\t']) {
                    app.add_target(t);
                }
            }
            KeyCode::Backspace => {
                buf.pop();
            }
            KeyCode::Char(c) => buf.push(c),
            _ => {}
        }
        return;
    }
    match code {
        KeyCode::Char('q') | KeyCode::Esc => app.quit = true,
        KeyCode::Char('?') => app.help = !app.help,
        KeyCode::Up => {
            app.scroll_card(app.sel, -1);
        }
        KeyCode::Down => {
            app.scroll_card(app.sel, 1);
        }
        KeyCode::PageUp => {
            app.scroll_card(app.sel, -5);
        }
        KeyCode::PageDown => {
            app.scroll_card(app.sel, 5);
        }
        KeyCode::Home => {
            app.scroll_edge(app.sel, false);
        }
        KeyCode::End => {
            app.scroll_edge(app.sel, true);
        }
        KeyCode::Tab | KeyCode::Right => {
            if !app.hosts.is_empty() {
                app.sel = (app.sel + 1) % app.hosts.len();
                app.follow_sel();
            }
        }
        KeyCode::BackTab | KeyCode::Left => {
            if !app.hosts.is_empty() {
                app.sel = (app.sel + app.hosts.len() - 1) % app.hosts.len();
                app.follow_sel();
            }
        }
        KeyCode::Char('[') => {
            app.flip_page(-1);
        }
        KeyCode::Char(']') => {
            app.flip_page(1);
        }
        KeyCode::Char('a') => {
            if app.hosts.len() >= MAX_HOSTS {
                app.note = Some(format!("max {MAX_HOSTS} hosts — drop one with [x] first"));
            } else {
                app.note = None;
                app.input = Some(String::new());
            }
        }
        KeyCode::Char(c @ '1'..='8') => {
            let i = c as usize - '1' as usize;
            if i < app.hosts.len() {
                app.sel = i;
                app.follow_sel();
            }
        }
        KeyCode::Char('x') | KeyCode::Delete => {
            app.remove_selected();
            app.note = None;
        }
        KeyCode::Char('r') => {
            app.restart_all();
        }
        KeyCode::Char('p') => {
            let np = !app.paused;
            app.set_paused(np);
        }
        KeyCode::Char('t') => {
            let n = crate::theme::next(app.theme_idx);
            app.set_theme(n);
        }
        KeyCode::Char('T') => {
            let p = crate::theme::prev(app.theme_idx);
            app.set_theme(p);
        }
        KeyCode::Char('+') | KeyCode::Char('=') => {
            app.set_interval(app.interval + 1);
        }
        KeyCode::Char('-') | KeyCode::Char('_') => {
            app.set_interval(app.interval.saturating_sub(1));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// demo mode: real App bookkeeping, no ssh spawned
    fn app_with(names: &[&str]) -> App {
        let ts: Vec<String> = names.iter().map(|s| s.to_string()).collect();
        App::new(&ts, 1, true)
    }

    fn order(app: &App) -> Vec<String> {
        app.hosts.iter().map(|h| h.target.clone()).collect()
    }

    #[test]
    fn four_hosts_fit_one_screen() {
        let app = app_with(&["a", "b", "c", "d"]);
        assert_eq!(app.pages(), 1);
        assert_eq!(app.page, 0);
        assert_eq!(app.sel, 0);
        assert_eq!(order(&app), ["a", "b", "c", "d"]);
    }

    #[test]
    fn the_fifth_host_opens_screen_two() {
        let mut app = app_with(&["a", "b", "c", "d"]);
        app.sel = 1; // highlight b: paging ignores focus, hosts stay in order
        app.add_target("e");
        assert_eq!(order(&app), ["a", "b", "c", "d", "e"]);
        assert_eq!(app.pages(), 2);
        assert_eq!(app.sel, 4); // focus lands on the new card
        assert_eq!(app.page, 1); // and on the screen it lives on
        app.add_target("f");
        assert_eq!(order(&app), ["a", "b", "c", "d", "e", "f"]);
        assert_eq!(app.page, 1);
        assert_eq!(app.sel, 5);
    }

    #[test]
    fn brackets_flip_screens_and_wrap() {
        let mut app = app_with(&["a", "b", "c", "d", "e", "f"]);
        app.sel = 0;
        app.follow_sel();
        assert_eq!(app.page, 0);
        handle_key(&mut app, KeyCode::Char(']'), KeyModifiers::NONE);
        assert_eq!(app.page, 1);
        assert_eq!(app.sel, 4); // focus moved onto the shown screen
        handle_key(&mut app, KeyCode::Char(']'), KeyModifiers::NONE);
        assert_eq!(app.page, 0);
        assert_eq!(app.sel, 0);
        handle_key(&mut app, KeyCode::Char('['), KeyModifiers::NONE);
        assert_eq!(app.page, 1);
    }

    #[test]
    fn focus_crossing_a_screen_boundary_flips_the_screen() {
        let mut app = app_with(&["a", "b", "c", "d", "e"]);
        app.sel = 3;
        app.follow_sel();
        assert_eq!(app.page, 0);
        handle_key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.sel, 4);
        assert_eq!(app.page, 1);
        handle_key(&mut app, KeyCode::BackTab, KeyModifiers::NONE);
        assert_eq!(app.sel, 3);
        assert_eq!(app.page, 0);
        // the number keys jump screens too
        handle_key(&mut app, KeyCode::Char('5'), KeyModifiers::NONE);
        assert_eq!(app.sel, 4);
        assert_eq!(app.page, 1);
    }

    #[test]
    fn one_screen_ignores_the_flip_keys() {
        let mut app = app_with(&["a", "b", "c", "d"]);
        handle_key(&mut app, KeyCode::Char(']'), KeyModifiers::NONE);
        handle_key(&mut app, KeyCode::Char('['), KeyModifiers::NONE);
        assert_eq!(app.page, 0);
        assert_eq!(app.sel, 0);
    }

    #[test]
    fn option_shaped_and_multiline_targets_are_refused() {
        let mut app = app_with(&["a"]);
        app.add_target("-oProxyCommand=id");
        app.add_target("host\nwithnewline");
        app.add_target("two words");
        assert_eq!(order(&app), ["a"]);
        assert!(app.note.is_some());
        // a real host with every character a target legitimately uses still lands
        app.add_target("user@web-01.lan:2222");
        assert_eq!(order(&app), ["a", "user@web-01.lan:2222"]);
    }

    #[test]
    fn ninth_host_is_refused() {
        let mut app = app_with(&["a", "b", "c", "d", "e", "f", "g", "h"]);
        app.add_target("i");
        assert_eq!(app.hosts.len(), 8);
        assert!(app.note.is_some());
    }

    #[test]
    fn removing_pulls_the_list_back_onto_one_screen() {
        let mut app = app_with(&["a", "b", "c", "d", "e"]);
        assert_eq!(app.page, 1);
        app.sel = 4;
        app.remove_selected();
        assert_eq!(order(&app), ["a", "b", "c", "d"]);
        assert_eq!(app.pages(), 1);
        assert_eq!(app.page, 0);
        assert_eq!(app.sel, 3);
        // dropping a card on screen 1 shifts the rest up; screen stays valid
        let mut app = app_with(&["a", "b", "c", "d", "e", "f"]);
        app.sel = 0;
        app.follow_sel();
        app.remove_selected(); // a
        assert_eq!(order(&app), ["b", "c", "d", "e", "f"]);
        app.sel = 4; // f, now first card of screen 2
        app.follow_sel();
        assert_eq!(app.page, 1);
        app.remove_selected();
        assert_eq!(order(&app), ["b", "c", "d", "e"]);
        assert_eq!(app.page, 0);
    }

    #[test]
    fn add_flow_types_and_commits() {
        let mut app = app_with(&["a"]);
        handle_key(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(app.input.as_deref(), Some(""));
        handle_key(&mut app, KeyCode::Char('b'), KeyModifiers::NONE);
        handle_key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.input, None);
        assert_eq!(order(&app), ["a", "b"]);
        // Esc discards the buffer
        handle_key(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
        handle_key(&mut app, KeyCode::Char('z'), KeyModifiers::NONE);
        handle_key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        assert_eq!(order(&app), ["a", "b"]);
    }

    #[test]
    fn q_and_ctrl_c_set_quit_for_the_terminal_front_end() {
        let mut app = app_with(&["a"]);
        handle_key(&mut app, KeyCode::Char('q'), KeyModifiers::NONE);
        assert!(app.quit);
        app.quit = false;
        handle_key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(app.quit);
    }

    #[test]
    fn t_and_T_cycle_the_color_scheme_both_ways() {
        let mut app = app_with(&["a"]);
        app.persist_theme = false;
        let start = app.theme_idx;
        handle_key(&mut app, KeyCode::Char('t'), KeyModifiers::NONE);
        assert_eq!(app.theme_idx, crate::theme::next(start));
        handle_key(&mut app, KeyCode::Char('T'), KeyModifiers::NONE);
        assert_eq!(app.theme_idx, start);
        // wrap at both ends
        app.set_theme(crate::theme::THEMES.len() - 1);
        handle_key(&mut app, KeyCode::Char('t'), KeyModifiers::NONE);
        assert_eq!(app.theme_idx, 0);
        handle_key(&mut app, KeyCode::Char('T'), KeyModifiers::NONE);
        assert_eq!(app.theme_idx, crate::theme::THEMES.len() - 1);
        assert!(app.set_theme_by_name("paper"));
        assert_eq!(app.theme().name, "paper");
        assert!(!app.set_theme_by_name("bogus"));
    }
}
