//! Layout of the console screen as plain data: lines made of styled pieces of text.
//! No terminal calls here, so everything is tested as text. `tui.rs` draws it.
//!
//! Rules: the numbers in view, no paths and no ids, and alerts (red) only when something is
//! really wrong. Every text comes from `lang.rs`, in the language chosen with `--lang`.

use crate::api::OTHER_MODEL;
use crate::collect::{ApiState, Phase, Row, Snapshot, WINDOWS, Work};
use crate::lang::{Lang, fill};
use crate::store::Totals;
use std::collections::BTreeMap;

pub const MIN_WIDTH: usize = 72;
pub const MAX_WIDTH: usize = 112;
const PAGE_STEP: usize = 5;
const BAR_CELLS: usize = 20;
/// The share of the week from which the percentage turns red.
const WEEK_ALERT_PCT: f64 = 85.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Plain,
    Dim,
    Heading,
    Accent,
    Ok,
    Alert,
    Bold,
}

#[derive(Clone, Debug)]
pub struct Seg {
    pub text: String,
    pub style: Style,
}

#[derive(Clone, Debug, Default)]
pub struct Line {
    pub segs: Vec<Seg>,
}

impl Line {
    fn new() -> Self {
        Self::default()
    }

    fn with(mut self, text: impl Into<String>, style: Style) -> Self {
        self.segs.push(Seg {
            text: text.into(),
            style,
        });
        self
    }

    pub fn plain(&self) -> String {
        self.segs.iter().map(|s| s.text.as_str()).collect()
    }
}

pub struct Layout {
    pub pinned: Vec<Line>,
    pub body: Vec<Line>,
    pub footer: Line,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Sessions,
    Work,
    Categories,
    Models,
    Api,
}

/// The tabs in screen order; their names are `Texts::tabs`, in the same order.
const TABS: [Tab; 5] = [
    Tab::Sessions,
    Tab::Work,
    Tab::Categories,
    Tab::Models,
    Tab::Api,
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    NextTab,
    PrevTab,
    Window(usize),
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

pub struct UiState {
    pub tab: Tab,
    pub window: usize,
    pub scroll: usize,
    pub lang: Lang,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            tab: Tab::Sessions,
            window: 0,
            scroll: 0,
            lang: Lang::default(),
        }
    }
}

impl UiState {
    pub fn apply(&mut self, action: Action, body_len: usize, view_h: usize) {
        let max = body_len.saturating_sub(view_h);
        match action {
            Action::NextTab | Action::PrevTab => {
                let i = TABS.iter().position(|t| *t == self.tab).unwrap_or(0);
                let n = TABS.len();
                self.tab = TABS[if action == Action::NextTab {
                    (i + 1) % n
                } else {
                    (i + n - 1) % n
                }];
                self.scroll = 0;
            }
            Action::Window(w) => self.window = w.min(WINDOWS - 1),
            Action::Up => self.scroll = self.scroll.saturating_sub(1),
            Action::Down => self.scroll = (self.scroll + 1).min(max),
            Action::PageUp => self.scroll = self.scroll.saturating_sub(PAGE_STEP),
            Action::PageDown => self.scroll = (self.scroll + PAGE_STEP).min(max),
            Action::Home => self.scroll = 0,
            Action::End => self.scroll = max,
        }
        self.scroll = self.scroll.min(max);
    }
}

// ---------- number and text helpers ----------
// Spanish: "1.234 $", "12,34 $". English: "$1,234", "$12.34". Tokens: 12 k, 38,2 M / 38.2 M.

pub fn tokens(lang: Lang, n: u64) -> String {
    let n = n as f64;
    if n >= 1e9 {
        format!("{} G", lang.decimal(n / 1e9, 1))
    } else if n >= 1e6 {
        format!("{} M", lang.decimal(n / 1e6, 1))
    } else if n >= 1e3 {
        format!("{} k", lang.decimal(n / 1e3, 0))
    } else {
        format!("{}", n as u64)
    }
}

pub fn money(lang: Lang, dollars: f64) -> String {
    let amount = if dollars >= 1000.0 {
        let digits = (dollars.round() as u64).to_string();
        let mut out = String::new();
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                out.push(lang.thousands_mark());
            }
            out.push(c);
        }
        out
    } else {
        lang.decimal(dollars, 2)
    };
    match lang {
        Lang::En => format!("${amount}"),
        Lang::Es => format!("{amount} $"),
    }
}

/// A whole percentage the way the language writes it: "39 %" or "39%".
fn percent(lang: Lang, pct: f64) -> String {
    format!("{}{}", lang.decimal(pct, 0), lang.texts().percent_suffix)
}

pub fn duration(secs: i64) -> String {
    let secs = secs.max(0);
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    match (d, h) {
        (0, 0) => format!("{m} min"),
        (0, _) => format!("{h} h {m} min"),
        _ => format!("{d} d {h} h"),
    }
}

fn bar_of(pct: f64, cells: usize) -> String {
    let filled = ((pct / 100.0).clamp(0.0, 1.0) * cells as f64).round() as usize;
    format!("{}{}", "█".repeat(filled), "░".repeat(cells - filled))
}

fn bar(pct: f64) -> String {
    bar_of(pct, BAR_CELLS)
}

fn fit(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        format!("{text}{}", " ".repeat(width - count))
    } else {
        let kept: String = text.chars().take(width.saturating_sub(1)).collect();
        format!("{kept}…")
    }
}

fn right(text: &str, width: usize) -> String {
    format!(
        "{}{text}",
        " ".repeat(width.saturating_sub(text.chars().count()))
    )
}

// ---------- the screen ----------

struct Cols {
    name: usize,
}

const TOKENS_W: usize = 9;
const CACHE_W: usize = 9;
const COST_W: usize = 11;
const RATE_W: usize = 22;

fn header(snap: &Snapshot, ui: &UiState, clock: &str, width: usize) -> Vec<Line> {
    let lang = ui.lang;
    let t = lang.texts();
    let mut lines = Vec::new();
    lines.push(
        Line::new()
            .with(t.title, Style::Bold)
            .with(
                format!("   {}", fit(t.subtitle, width.saturating_sub(40))),
                Style::Dim,
            )
            .with(clock.to_string(), Style::Dim),
    );

    let mut plan = Line::new().with(t.plan_heading, Style::Heading);
    match snap.week_percent {
        Some(pct) => {
            let style = if pct >= WEEK_ALERT_PCT {
                Style::Alert
            } else {
                Style::Ok
            };
            plan = plan
                .with(format!("≈ {}  ", percent(lang, pct)), style)
                .with(bar(pct), style);
        }
        None => plan = plan.with(t.plan_not_calibrated, Style::Dim),
    }
    lines.push(plan.with(
        fill(
            t.plan_resets_in,
            &[("time", &duration(snap.resets_in_secs))],
        ),
        Style::Dim,
    ));

    let mut totals = Line::new().with(" ", Style::Plain);
    for (w, name) in t.windows.iter().enumerate() {
        let total = &snap.total[w];
        let style = if w == ui.window {
            Style::Accent
        } else {
            Style::Plain
        };
        totals = totals
            .with(format!("{name} {}", money(lang, total.cost)), style)
            .with(
                format!(" ({})   ", tokens(lang, total.tokens.fresh())),
                Style::Dim,
            );
    }
    lines.push(totals);

    lines.push(match &snap.api {
        ApiState::NoKey => Line::new().with(t.api_no_key_line, Style::Dim),
        ApiState::Loading => Line::new().with(t.api_loading_line, Style::Dim),
        ApiState::Failed(why) => Line::new().with(
            fill(t.api_failed_line, &[("why", &why.message(lang))]),
            Style::Alert,
        ),
        ApiState::Ready { today, month, .. } => {
            Line::new().with(t.api_heading, Style::Heading).with(
                fill(
                    t.api_ready_line,
                    &[
                        ("today", &money(lang, *today)),
                        ("month", &money(lang, *month)),
                    ],
                ),
                Style::Plain,
            )
        }
    });

    let mut tabs = Line::new().with(" ", Style::Plain);
    for (tab, name) in TABS.into_iter().zip(t.tabs) {
        let style = if tab == ui.tab {
            Style::Accent
        } else {
            Style::Dim
        };
        tabs = tabs
            .with(
                if tab == ui.tab {
                    format!("[{name}]")
                } else {
                    format!(" {name} ")
                },
                style,
            )
            .with(" ", Style::Plain);
    }
    lines.push(tabs.with(
        format!("{}{}", t.window_label, t.windows[ui.window]),
        Style::Dim,
    ));
    lines
}

fn column_titles(lang: Lang, first: &str, cols: &Cols, with_rate: bool) -> Line {
    let t = lang.texts();
    let mut line = Line::new()
        .with(format!("   {}", fit(first, cols.name)), Style::Dim)
        .with(
            format!(
                "{}{}{}",
                right(t.col_tokens, TOKENS_W),
                right(t.col_cache, CACHE_W),
                right(t.col_cost, COST_W)
            ),
            Style::Dim,
        );
    if with_rate {
        line = line.with(format!("  {}", fit(t.col_rate, RATE_W)), Style::Dim);
    }
    line
}

fn amounts(lang: Lang, t: &Totals, style: Style) -> Vec<Seg> {
    vec![
        Seg {
            text: right(&tokens(lang, t.tokens.fresh()), TOKENS_W),
            style,
        },
        Seg {
            text: right(&tokens(lang, t.tokens.cache_read), CACHE_W),
            style: Style::Dim,
        },
        Seg {
            text: right(&money(lang, t.cost), COST_W),
            style,
        },
    ]
}

fn session_line(row: &Row, w: usize, now: i64, cols: &Cols, lang: Lang) -> Line {
    let mark = if row.active { "● " } else { "  " };
    let mut label = row.label.clone();
    if row.runs > 1 {
        label = format!("{label} ×{}", row.runs);
    }
    let mut line = Line::new()
        .with(
            format!(" {mark}"),
            if row.active { Style::Ok } else { Style::Plain },
        )
        .with(fit(&label, cols.name), Style::Plain);
    line.segs
        .extend(amounts(lang, &row.totals[w], Style::Plain));
    if row.active && row.tokens_per_min > 0.0 {
        line = line.with(
            format!(
                "  ▲ {}/min · {}/h",
                tokens(lang, row.tokens_per_min as u64),
                money(lang, row.usd_per_hour)
            ),
            Style::Ok,
        );
    } else if row.active {
        line = line.with(
            fill(
                lang.texts().quiet_for,
                &[("time", &duration(now - row.last_ts))],
            ),
            Style::Dim,
        );
    }
    line
}

fn sessions_body(snap: &Snapshot, ui: &UiState, cols: &Cols) -> Vec<Line> {
    let w = ui.window;
    let mut rows: Vec<&Row> = snap.rows.iter().filter(|r| r.totals[w].msgs > 0).collect();
    rows.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.totals[w].cost.total_cmp(&a.totals[w].cost))
    });
    let lang = ui.lang;
    let t = lang.texts();
    let mut lines = vec![column_titles(lang, t.col_session, cols, true)];
    if rows.is_empty() {
        lines.push(Line::new().with(t.nothing_here, Style::Dim));
    }
    lines.extend(
        rows.iter()
            .map(|r| session_line(r, w, snap.now, cols, lang)),
    );
    lines
}

fn work_body(snap: &Snapshot, ui: &UiState, cols: &Cols) -> Vec<Line> {
    let w = ui.window;
    let mut works: Vec<&Work> = snap.works.iter().filter(|x| x.totals[w].msgs > 0).collect();
    works.sort_by(|a, b| {
        b.active
            .cmp(&a.active)
            .then(b.totals[w].cost.total_cmp(&a.totals[w].cost))
    });
    let lang = ui.lang;
    let t = lang.texts();
    let mut lines = vec![column_titles(lang, t.col_job, cols, false)];
    if works.is_empty() {
        lines.push(Line::new().with(t.nothing_here, Style::Dim));
    }
    for work in works {
        let mut label = work.name.clone();
        if work.sessions > 1 {
            label = format!("{label} ×{}", work.sessions);
        }
        let mark = if work.active { "● " } else { "  " };
        let mut line = Line::new()
            .with(
                format!(" {mark}"),
                if work.active { Style::Ok } else { Style::Plain },
            )
            .with(fit(&label, cols.name), Style::Bold);
        line.segs
            .extend(amounts(lang, &work.totals[w], Style::Plain));
        lines.push(line);
        let phases: Vec<&Phase> = work
            .phases
            .iter()
            .filter(|p| p.totals[w].msgs > 0)
            .collect();
        let only_unnamed = phases.len() == 1 && phases[0].name.is_empty();
        if only_unnamed {
            continue;
        }
        for phase in phases {
            let name = if phase.name.is_empty() {
                t.no_phase
            } else {
                phase.name.as_str()
            };
            let mut sub = Line::new().with(
                format!("      {}", fit(name, cols.name.saturating_sub(3))),
                Style::Plain,
            );
            sub.segs.extend(amounts(lang, &phase.totals[w], Style::Dim));
            lines.push(sub);
        }
    }
    lines
}

fn share_line(
    lang: Lang,
    label: &str,
    t: &Totals,
    total_cost: f64,
    cols: &Cols,
    extra: &str,
) -> Line {
    let share = if total_cost > 0.0 {
        t.cost / total_cost * 100.0
    } else {
        0.0
    };
    let mut line = Line::new().with(
        format!("   {}", fit(&format!("{label}{extra}"), cols.name)),
        Style::Plain,
    );
    line.segs.extend(amounts(lang, t, Style::Plain));
    line.with(
        format!(
            "  {} {:>3}{}",
            bar_of(share, 10),
            share.round() as u32,
            lang.texts().percent_suffix
        ),
        Style::Dim,
    )
}

fn categories_body(snap: &Snapshot, ui: &UiState, cols: &Cols) -> Vec<Line> {
    let w = ui.window;
    let mut groups: BTreeMap<&str, (Totals, u32)> = BTreeMap::new();
    for row in snap.rows.iter().filter(|r| r.totals[w].msgs > 0) {
        let entry = groups.entry(row.category.as_str()).or_default();
        entry.0.add(&row.totals[w]);
        entry.1 += row.runs;
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    groups.sort_by(|a, b| b.1.0.cost.total_cmp(&a.1.0.cost));
    let lang = ui.lang;
    let texts = lang.texts();
    let mut lines = vec![column_titles(lang, texts.col_purpose, cols, false)];
    lines.extend(groups.iter().map(|(name, (t, n))| {
        share_line(lang, name, t, snap.total[w].cost, cols, &format!("  ({n})"))
    }));
    if groups.is_empty() {
        lines.push(Line::new().with(texts.nothing_here, Style::Dim));
    }
    lines
}

fn models_body(snap: &Snapshot, ui: &UiState, cols: &Cols) -> Vec<Line> {
    let w = ui.window;
    let mut models: Vec<_> = snap.models.iter().filter(|(_, t)| t[w].msgs > 0).collect();
    models.sort_by(|a, b| b.1[w].cost.total_cmp(&a.1[w].cost));
    let lang = ui.lang;
    let texts = lang.texts();
    let mut lines = vec![column_titles(lang, texts.col_model, cols, false)];
    lines.extend(models.iter().map(|(name, t)| {
        let extra = if t[w].unpriced > 0 {
            texts.no_known_price
        } else {
            ""
        };
        share_line(lang, name, &t[w], snap.total[w].cost, cols, extra)
    }));
    lines
}

fn api_body(snap: &Snapshot, lang: Lang) -> Vec<Line> {
    let t = lang.texts();
    match &snap.api {
        ApiState::Ready {
            today,
            month,
            by_model,
        } => {
            let totals = fill(
                t.api_body_ready,
                &[
                    ("today", &money(lang, *today)),
                    ("month", &money(lang, *month)),
                ],
            );
            let mut lines = vec![Line::new().with(totals, Style::Bold)];
            lines.push(Line::new().with(t.api_by_model, Style::Dim));
            lines.extend(by_model.iter().map(|(m, c)| {
                let name = if m == OTHER_MODEL { t.other_model } else { m };
                Line::new().with(
                    format!("   {}{}", fit(name, 40), right(&money(lang, *c), COST_W)),
                    Style::Plain,
                )
            }));
            lines
        }
        ApiState::NoKey => vec![
            Line::new().with(t.api_need_key, Style::Plain),
            Line::new().with(t.api_key_hint, Style::Dim),
        ],
        ApiState::Loading => vec![Line::new().with(t.api_querying, Style::Dim)],
        ApiState::Failed(why) => vec![Line::new().with(
            fill(t.api_body_failed, &[("why", &why.message(lang))]),
            Style::Alert,
        )],
    }
}

fn footer(snap: &Snapshot, age_secs: u64, lang: Lang) -> Line {
    let t = lang.texts();
    if let Some((done, total)) = snap.loading {
        let pct = (done * 100 / total.max(1)).to_string();
        return Line::new().with(
            fill(
                t.footer_loading,
                &[("pct", &format!("{pct}{}", t.percent_suffix))],
            ),
            Style::Accent,
        );
    }
    Line::new().with(
        fill(
            t.footer_keys,
            &[
                ("sessions", &snap.sessions.to_string()),
                ("days", &snap.history_days.to_string()),
                ("age", &age_secs.to_string()),
            ],
        ),
        Style::Dim,
    )
}

pub fn layout(snap: &Snapshot, ui: &UiState, width: usize, clock: &str, age_secs: u64) -> Layout {
    let width = width.clamp(MIN_WIDTH, MAX_WIDTH);
    let cols = Cols {
        name: width
            .saturating_sub(3 + TOKENS_W + CACHE_W + COST_W + 2 + RATE_W)
            .max(20),
    };
    let body = match ui.tab {
        Tab::Sessions => sessions_body(snap, ui, &cols),
        Tab::Work => work_body(snap, ui, &cols),
        Tab::Categories => categories_body(snap, ui, &cols),
        Tab::Models => models_body(snap, ui, &cols),
        Tab::Api => api_body(snap, ui.lang),
    };
    Layout {
        pinned: header(snap, ui, clock, width),
        body,
        footer: footer(snap, age_secs, ui.lang),
    }
}

pub fn render_plain(layout: &Layout) -> String {
    layout
        .pinned
        .iter()
        .chain(&layout.body)
        .chain(std::iter::once(&layout.footer))
        .map(|l| l.plain().trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiError;
    use crate::usage::Tokens;

    fn totals(output: u64, cache: u64, cost: f64, msgs: u32) -> Totals {
        Totals {
            tokens: Tokens {
                output,
                cache_read: cache,
                ..Tokens::default()
            },
            cost,
            msgs,
            unpriced: 0,
        }
    }

    fn row(label: &str, category: &str, today: Totals, active: bool, runs: u32) -> Row {
        Row {
            label: label.into(),
            category: category.into(),
            scheduled: runs > 1,
            runs,
            totals: [today, today, today],
            active,
            tokens_per_min: if active { 85_000.0 } else { 0.0 },
            usd_per_hour: if active { 4.2 } else { 0.0 },
            last_ts: 0,
        }
    }

    fn snap() -> Snapshot {
        let rows = vec![
            row(
                "Token spend monitor",
                "Tooling and setup",
                totals(1_200_000, 60_000_000, 31.5, 40),
                true,
                1,
            ),
            row(
                "Edit the demo video",
                "Video, image and audio",
                totals(3_000_000, 90_000_000, 88.0, 90),
                false,
                1,
            ),
            row(
                "Nightly digest of alerts",
                "Scheduled tasks",
                totals(100_000, 2_000_000, 2.0, 25),
                false,
                25,
            ),
        ];
        let mut total = [Totals::default(); WINDOWS];
        for r in &rows {
            for w in 0..WINDOWS {
                total[w].add(&r.totals[w]);
            }
        }
        Snapshot {
            now: 0,
            models: vec![("claude-opus-5-5".into(), [total[0], total[1], total[2]])],
            rows,
            total,
            week_percent: Some(39.0),
            resets_in_secs: 4 * 86400 + 20 * 3600,
            api: ApiState::NoKey,
            loading: None,
            history_days: 30,
            sessions: 3,
            duplicates: 0,
            works: Vec::new(),
        }
    }

    fn es() -> UiState {
        UiState {
            lang: Lang::Es,
            ..UiState::default()
        }
    }

    fn en() -> UiState {
        UiState::default()
    }

    fn on_tab(ui: UiState, tab: Tab) -> UiState {
        UiState { tab, ..ui }
    }

    fn screen(ui: &UiState, snap: &Snapshot, width: usize) -> String {
        render_plain(&layout(snap, ui, width, "17:25", 2))
    }

    #[test]
    fn numbers_use_spanish_formats() {
        let es = Lang::Es;
        assert_eq!(tokens(es, 999), "999");
        assert_eq!(tokens(es, 12_345), "12 k");
        assert_eq!(tokens(es, 38_200_000), "38,2 M");
        assert_eq!(tokens(es, 4_100_000_000), "4,1 G");
        assert_eq!(money(es, 412.3), "412,30 $");
        assert_eq!(money(es, 2150.4), "2.150 $");
        assert_eq!(money(es, 1_234_567.0), "1.234.567 $");
        assert_eq!(duration(4 * 86400 + 20 * 3600), "4 d 20 h");
        assert_eq!(duration(3 * 3600 + 5 * 60), "3 h 5 min");
        assert_eq!(duration(12 * 60), "12 min");
    }

    #[test]
    fn numbers_use_english_formats() {
        let en = Lang::En;
        assert_eq!(tokens(en, 999), "999");
        assert_eq!(tokens(en, 12_345), "12 k");
        assert_eq!(tokens(en, 38_200_000), "38.2 M");
        assert_eq!(tokens(en, 4_100_000_000), "4.1 G");
        assert_eq!(money(en, 412.3), "$412.30");
        assert_eq!(money(en, 12.345), "$12.35");
        assert_eq!(money(en, 2150.4), "$2,150");
        assert_eq!(money(en, 1_234_567.0), "$1,234,567");
        assert_eq!(money(en, 0.0), "$0.00");
        // Durations read the same in both languages.
        assert_eq!(duration(4 * 86400 + 16 * 3600), "4 d 16 h");
        assert_eq!(duration(3 * 3600 + 5 * 60), "3 h 5 min");
        assert_eq!(duration(-5), "0 min");
    }

    #[test]
    fn the_english_header_names_everything_in_english() {
        let text = screen(&en(), &snap(), 100);
        let header: Vec<&str> = text.lines().take(5).collect();
        assert!(header[0].contains("Claude spend") && header[0].contains("17:25"));
        assert!(
            header[1].contains("Subscription, this week")
                && header[1].contains("≈ 39%")
                && header[1].contains("resets in 4 d 20 h"),
            "{}",
            header[1]
        );
        assert!(
            header[2].contains("Today $121.50")
                && header[2].contains("Week")
                && header[2].contains("30 days"),
            "{}",
            header[2]
        );
        assert!(
            header[3].contains("Console API: admin key missing (variable ANTHROPIC_ADMIN_KEY)"),
            "{}",
            header[3]
        );
        assert!(
            header[4].contains("[Sessions]")
                && header[4].contains("By job")
                && header[4].contains("By purpose")
                && header[4].contains("Models")
                && header[4].contains("window: Today"),
            "{}",
            header[4]
        );
        assert!(!text.contains("Hoy") && !text.contains("Semana") && !text.contains("Suscripción"));
    }

    #[test]
    fn an_uncalibrated_plan_says_how_to_calibrate_in_each_language() {
        let mut s = snap();
        s.week_percent = None;
        assert!(
            screen(&en(), &s, 100)
                .contains("not calibrated (use --calibrate with the % you see in the app)")
        );
        assert!(
            screen(&es(), &s, 100)
                .contains("sin calibrar (usa --calibrar con el % que ves en la app)")
        );
    }

    #[test]
    fn the_english_sessions_screen_shows_the_live_one_first_with_its_rate_and_numbers() {
        let text = screen(&en(), &snap(), 100);
        let lines: Vec<&str> = text.lines().collect();
        assert!(
            lines.iter().any(|l| l.contains("Session")
                && l.contains("Cache")
                && l.contains("Cost")
                && l.contains("Now (per minute)")),
            "column titles"
        );
        let first = lines
            .iter()
            .position(|l| l.contains("Token spend monitor"))
            .unwrap();
        assert!(
            lines[first].contains('●')
                && lines[first].contains("85 k/min")
                && lines[first].contains("$4.20/h")
                && lines[first].contains("1.2 M")
                && lines[first].contains("60.0 M")
                && lines[first].contains("$31.50"),
            "{}",
            lines[first]
        );
        assert!(text.contains("Nightly digest of alerts ×25"));
        assert!(text.contains("3 sessions · 30 days"), "{text}");
        assert!(text.contains("q quit") && text.contains("2 s ago") && text.contains("t today"));
    }

    #[test]
    fn a_quiet_live_session_says_so_in_english() {
        let mut s = snap();
        s.now = 600;
        s.rows[0].tokens_per_min = 0.0;
        s.rows[0].usd_per_hour = 0.0;
        s.rows[0].last_ts = 600 - 7 * 60;
        let text = screen(&en(), &s, 100);
        let line = text.lines().find(|l| l.contains("Token spend")).unwrap();
        assert!(
            line.contains("quiet for 7 min") && !line.contains("/min"),
            "{line}"
        );
    }

    #[test]
    fn the_english_categories_screen_adds_up_what_things_cost_by_purpose() {
        let text = screen(&on_tab(en(), Tab::Categories), &snap(), 100);
        assert!(text.contains("Purpose") && text.contains("[By purpose]"));
        let video = text
            .lines()
            .find(|l| l.contains("Video, image and audio"))
            .unwrap();
        assert!(video.contains("$88.00") && video.contains("72%"), "{video}");
        assert!(text.contains("Scheduled tasks") && text.contains("(25)"));
    }

    #[test]
    fn the_english_models_screen_flags_models_without_a_price() {
        let mut s = snap();
        s.models[0].1[0].unpriced = 2;
        let text = screen(&on_tab(en(), Tab::Models), &s, 100);
        assert!(
            text.contains("Model") && text.contains("claude-opus-5-5") && text.contains("$121.50")
        );
        assert!(text.contains("(no known price)"));
        let spanish = screen(&on_tab(es(), Tab::Models), &s, 100);
        assert!(spanish.contains("(sin precio conocido)"));
    }

    #[test]
    fn the_english_api_screen_says_what_it_knows_and_what_it_lacks() {
        let no_key = screen(&on_tab(en(), Tab::Api), &snap(), 100);
        assert!(
            no_key.contains("admin key from the Anthropic console")
                && no_key.contains("ANTHROPIC_ADMIN_KEY")
        );
        let mut ready = snap();
        ready.api = ApiState::Ready {
            today: 1.5,
            month: 1234.4,
            by_model: vec![
                ("claude-opus-5-5".into(), 12.4),
                (crate::api::OTHER_MODEL.into(), 0.5),
            ],
        };
        let text = screen(&on_tab(en(), Tab::Api), &ready, 100);
        assert!(
            text.contains("Today $1.50") && text.contains("this month $1,234"),
            "{text}"
        );
        assert!(text.contains("By model, this month:") && text.contains("$12.40"));
        assert!(text.contains("other") && !text.contains("otros"));
        assert!(screen(&on_tab(es(), Tab::Api), &ready, 100).contains("otros"));
        ready.api = ApiState::Loading;
        assert!(screen(&on_tab(en(), Tab::Api), &ready, 100).contains("Querying the console…"));
        ready.api = ApiState::Failed(ApiError::BadKey);
        let failed = screen(&on_tab(en(), Tab::Api), &ready, 100);
        assert!(
            failed.contains(
                "Could not read the API spend: the key is not valid or is not an admin key"
            ),
            "{failed}"
        );
        assert!(failed.contains("Console API: could not read ("));
        let failed_es = screen(&on_tab(es(), Tab::Api), &ready, 100);
        assert!(failed_es.contains(
            "No se pudo leer el gasto de la API: la clave no vale o no es de administrador"
        ));
    }

    #[test]
    fn the_english_work_screen_shows_jobs_with_phases_and_the_empty_message() {
        let mut s = snap();
        s.works = vec![
            work("Video: demo", &[("sketch 1", 6.0), ("tests", 12.5)], true),
            work("Nightly digest", &[("", 2.0)], false),
        ];
        let ui = on_tab(en(), Tab::Work);
        let text = screen(&ui, &s, 100);
        assert!(text.contains("Job") && text.contains("[By job]"));
        let lines: Vec<&str> = text.lines().collect();
        let job = lines
            .iter()
            .position(|l| l.contains("Video: demo"))
            .unwrap();
        assert!(lines[job].contains("$18.50"), "{}", lines[job]);
        assert!(lines[job + 1].contains("sketch 1") && lines[job + 1].contains("$6.00"));
        // A phase with no name is called "(no phase)" when it sits next to named ones.
        s.works = vec![work("Mixed", &[("", 1.0), ("review", 2.0)], false)];
        assert!(screen(&ui, &s, 100).contains("(no phase)"));
        assert!(screen(&on_tab(es(), Tab::Work), &s, 100).contains("(sin fase)"));
        s.works.clear();
        assert!(screen(&ui, &s, 100).contains("Nothing in this window yet."));
    }

    #[test]
    fn every_tab_says_when_the_window_is_empty_in_english() {
        let mut s = snap();
        s.rows.clear();
        s.works.clear();
        s.models.clear();
        for tab in [Tab::Sessions, Tab::Work, Tab::Categories] {
            let text = screen(&on_tab(en(), tab), &s, 100);
            assert!(text.contains("Nothing in this window yet."), "{tab:?}");
            assert!(!text.contains("Nada en esta ventana"));
        }
    }

    #[test]
    fn while_the_history_loads_the_english_footer_says_how_far_it_is() {
        let mut s = snap();
        s.loading = Some((30, 120));
        let text = screen(&en(), &s, 100);
        assert!(
            text.contains("Reading the history… 25%  (figures grow meanwhile)"),
            "{text}"
        );
    }

    #[test]
    fn the_small_window_and_start_messages_exist_in_both_languages() {
        assert_eq!(
            Lang::En.texts().small_window,
            "Window too small: make it bigger. (q to quit)"
        );
        assert_eq!(
            Lang::Es.texts().small_window,
            "Ventana pequeña: agrándala. (q para salir)"
        );
        assert_eq!(Lang::En.texts().reading_sessions, "Reading sessions…");
        assert_eq!(Lang::Es.texts().reading_sessions, "Leyendo las sesiones…");
    }

    #[test]
    fn the_window_keys_the_footer_names_exist_in_each_language() {
        let en_footer = screen(&en(), &snap(), 100);
        let es_footer = screen(&es(), &snap(), 100);
        assert!(en_footer.contains("t today · w week · m 30 days"));
        assert!(es_footer.contains("h hoy · s semana · m 30 días"));
    }

    #[test]
    fn the_sessions_screen_shows_the_live_one_first_with_its_rate_and_numbers() {
        let text = screen(&es(), &snap(), 100);
        let lines: Vec<&str> = text.lines().collect();
        let first = lines
            .iter()
            .position(|l| l.contains("Token spend monitor"))
            .unwrap();
        assert!(
            lines[first].contains('●')
                && lines[first].contains("85 k/min")
                && lines[first].contains("4,20 $/h"),
            "{}",
            lines[first]
        );
        assert!(
            lines[first].contains("1,2 M")
                && lines[first].contains("60,0 M")
                && lines[first].contains("31,50 $")
        );
        assert!(text.find("Token spend").unwrap() < text.find("Edit the demo").unwrap());
        assert!(text.contains("Nightly digest of alerts ×25"));
        assert!(text.contains("≈ 39 %") && text.contains("se reinicia en 4 d 20 h"));
    }

    #[test]
    fn a_live_session_with_no_recent_tokens_says_how_long_it_has_been_quiet() {
        let mut s = snap();
        s.now = 600;
        s.rows[0].tokens_per_min = 0.0;
        s.rows[0].usd_per_hour = 0.0;
        s.rows[0].last_ts = 600 - 7 * 60;
        let text = screen(&es(), &s, 100);
        let line = text.lines().find(|l| l.contains("Token spend")).unwrap();
        assert!(
            line.contains("quieta hace 7 min") && !line.contains("/min"),
            "{line}"
        );
    }

    #[test]
    fn the_categories_screen_adds_up_what_things_cost_by_purpose() {
        let ui = UiState {
            tab: Tab::Categories,
            ..es()
        };
        let text = screen(&ui, &snap(), 100);
        let video = text
            .lines()
            .find(|l| l.contains("Video, image and audio"))
            .unwrap();
        assert!(
            video.contains("88,00 $") && video.contains("72 %"),
            "{video}"
        );
        assert!(text.contains("Scheduled tasks") && text.contains("(25)"));
    }

    #[test]
    fn the_models_and_api_screens_say_what_they_know_and_what_they_lack() {
        let models = screen(
            &UiState {
                tab: Tab::Models,
                ..es()
            },
            &snap(),
            100,
        );
        assert!(models.contains("claude-opus-5-5") && models.contains("121,50 $"));
        let api = screen(
            &UiState {
                tab: Tab::Api,
                ..es()
            },
            &snap(),
            100,
        );
        assert!(api.contains("ANTHROPIC_ADMIN_KEY"));
        let mut ready = snap();
        ready.api = ApiState::Ready {
            today: 1.5,
            month: 12.4,
            by_model: vec![("claude-opus-5-5".into(), 12.4)],
        };
        let text = screen(
            &UiState {
                tab: Tab::Api,
                ..es()
            },
            &ready,
            100,
        );
        assert!(text.contains("hoy 1,50 $") || text.contains("Hoy 1,50 $"));
        assert!(text.contains("12,40 $"));
    }

    #[test]
    fn alerts_are_red_only_when_something_is_wrong() {
        let styles = |s: &Snapshot| -> Vec<Style> {
            layout(s, &es(), 100, "17:25", 2)
                .pinned
                .iter()
                .flat_map(|l| l.segs.iter().map(|g| g.style))
                .collect()
        };
        assert!(
            !styles(&snap()).contains(&Style::Alert),
            "a normal day has no alerts"
        );
        let mut bad = snap();
        bad.week_percent = Some(91.0);
        assert!(styles(&bad).contains(&Style::Alert));
        let mut failed = snap();
        failed.api = ApiState::Failed(ApiError::BadKey);
        assert!(styles(&failed).contains(&Style::Alert));
    }

    #[test]
    fn nothing_on_screen_is_a_path_or_exceeds_the_width() {
        for tab in [
            Tab::Sessions,
            Tab::Work,
            Tab::Categories,
            Tab::Models,
            Tab::Api,
        ] {
            for width in [72, 100, 140] {
                let l = layout(&snap(), &UiState { tab, ..es() }, width, "17:25", 2);
                for line in l
                    .pinned
                    .iter()
                    .chain(&l.body)
                    .chain(std::iter::once(&l.footer))
                {
                    let text = line.plain();
                    assert!(
                        text.chars().count() <= MAX_WIDTH + 24,
                        "too wide ({}): {text}",
                        text.chars().count()
                    );
                    assert!(
                        !text.contains('\\') && !text.contains(":/"),
                        "path-like text: {text}"
                    );
                }
            }
        }
    }

    #[test]
    fn while_the_history_loads_the_footer_says_how_far_it_is() {
        let mut s = snap();
        s.loading = Some((30, 120));
        assert!(screen(&es(), &s, 100).contains("Leyendo el historial… 25 %"));
    }

    fn work(name: &str, phases: &[(&str, f64)], active: bool) -> Work {
        let make = |cost: f64| {
            let t = totals((cost * 50_000.0) as u64, 1_000_000, cost, 10);
            [t, t, t]
        };
        Work {
            name: name.into(),
            sessions: 1,
            totals: make(phases.iter().map(|p| p.1).sum()),
            phases: phases
                .iter()
                .map(|(n, c)| Phase {
                    name: (*n).into(),
                    totals: make(*c),
                })
                .collect(),
            active,
            last_ts: 0,
        }
    }

    #[test]
    fn the_work_screen_shows_each_job_with_its_phases_underneath() {
        let mut s = snap();
        s.works = vec![
            work(
                "Video: demo",
                &[("sketch 1", 6.0), ("sketch 2", 4.0), ("tests", 12.5)],
                true,
            ),
            work("Nightly digest", &[("", 2.0)], false),
        ];
        let text = screen(
            &UiState {
                tab: Tab::Work,
                ..es()
            },
            &s,
            100,
        );
        let lines: Vec<&str> = text.lines().collect();
        let job = lines
            .iter()
            .position(|l| l.contains("Video: demo"))
            .unwrap();
        assert!(
            lines[job].contains('●') && lines[job].contains("22,50 $"),
            "{}",
            lines[job]
        );
        assert!(
            lines[job + 1].contains("sketch 1") && lines[job + 1].contains("6,00 $"),
            "{}",
            lines[job + 1]
        );
        assert!(
            lines[job + 2].contains("sketch 2")
                && lines[job + 3].contains("tests")
                && lines[job + 3].contains("12,50 $")
        );
        assert!(
            lines[job + 1].starts_with("      "),
            "phases are indented under their job"
        );
        let plain = lines
            .iter()
            .position(|l| l.contains("Nightly digest"))
            .unwrap();
        assert!(
            !lines[plain + 1].contains("2,00 $"),
            "a job with a single unnamed phase has no sub-line"
        );
    }

    #[test]
    fn the_work_screen_follows_the_window_and_says_when_it_is_empty() {
        let mut s = snap();
        s.works = vec![work("Video: demo", &[("sketch 1", 6.0)], false)];
        s.works[0].totals[0] = Totals::default();
        s.works[0].phases[0].totals[0] = Totals::default();
        let today = screen(
            &UiState {
                tab: Tab::Work,
                window: 0,
                scroll: 0,
                lang: Lang::Es,
            },
            &s,
            100,
        );
        assert!(!today.contains("Video: demo") && today.contains("Nada en esta ventana"));
        let week = screen(
            &UiState {
                tab: Tab::Work,
                window: 1,
                scroll: 0,
                lang: Lang::Es,
            },
            &s,
            100,
        );
        assert!(week.contains("Video: demo") && week.contains("6,00 $"));
    }

    #[test]
    fn keys_change_tab_window_and_scroll_within_bounds() {
        let mut ui = es();
        ui.apply(Action::NextTab, 50, 10);
        assert_eq!(ui.tab, Tab::Work);
        ui.apply(Action::NextTab, 50, 10);
        assert_eq!(ui.tab, Tab::Categories);
        ui.apply(Action::PrevTab, 50, 10);
        ui.apply(Action::PrevTab, 50, 10);
        ui.apply(Action::PrevTab, 50, 10);
        assert_eq!(ui.tab, Tab::Api, "wraps around");
        ui.apply(Action::Window(2), 50, 10);
        assert_eq!(ui.window, 2);
        ui.apply(Action::End, 50, 10);
        assert_eq!(ui.scroll, 40);
        ui.apply(Action::Down, 50, 10);
        assert_eq!(ui.scroll, 40, "cannot scroll past the end");
        ui.apply(Action::Home, 50, 10);
        ui.apply(Action::Up, 50, 10);
        assert_eq!(ui.scroll, 0);
    }
}
