//! token-monitor: a small, read-only live screen for the console that shows where Claude tokens
//! go and what they would cost, per session, per job, per purpose and per model.
//! The screen speaks English by default and Spanish with `--lang es`.

mod api;
mod classify;
mod collect;
mod lang;
mod parse;
mod plan;
mod records;
mod scan;
mod source;
mod store;
mod tui;
mod usage;
mod view;

use collect::Snapshot;
use lang::{Lang, fill};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc;
use std::time::Duration;

const DEFAULT_DAYS: u32 = 30;
const FRAME_WIDTH: usize = 100;
/// How long one reading step may take before the screen gets what is known so far.
const STEP_BUDGET: Duration = Duration::from_millis(1500);
const REFRESH_EVERY: Duration = Duration::from_secs(3);
const CACHE_EVERY: Duration = Duration::from_secs(120);
/// How long `--once` and `--frame` wait for the Console to answer.
const API_WAIT: Duration = Duration::from_secs(30);

#[derive(Default, Debug, PartialEq)]
struct Args {
    lang: Lang,
    days: Option<u32>,
    once: bool,
    frame: bool,
    tab: Option<view::Tab>,
    window: Option<usize>,
    calibrate: Option<f64>,
    /// Unix time of a weekly reset, from `--reset-at`.
    reset_at: Option<i64>,
}

/// The language asked for with `--lang`, `Lang::En` when it is not given.
/// Looked up before the rest so that even the errors come out in that language.
fn find_lang(args: &[String]) -> Result<Lang, ()> {
    match args.iter().position(|a| a == "--lang") {
        None => Ok(Lang::default()),
        Some(i) => args
            .get(i + 1)
            .and_then(|value| Lang::parse(value))
            .ok_or(()),
    }
}

fn tab_named(name: &str) -> Option<view::Tab> {
    Some(match name {
        "sessions" | "sesiones" => view::Tab::Sessions,
        "jobs" | "trabajo" => view::Tab::Work,
        "purposes" | "para-que" => view::Tab::Categories,
        "models" | "modelos" => view::Tab::Models,
        "api" => view::Tab::Api,
        _ => return None,
    })
}

fn window_named(name: &str) -> Option<usize> {
    Some(match name {
        "today" | "hoy" => 0,
        "week" | "semana" => 1,
        "30d" | "30dias" => 2,
        _ => return None,
    })
}

fn parse_args(args: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let args: Vec<String> = args.collect();
    let lang = find_lang(&args).map_err(|()| Lang::En.texts().err_lang_values.to_string())?;
    let t = lang.texts();
    let mut args = args.into_iter();
    let mut parsed = Args {
        lang,
        ..Args::default()
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--once" => parsed.once = true,
            "--frame" => parsed.frame = true,
            "--lang" => {
                args.next(); // already read by `find_lang`
            }
            "--days" => parsed.days = Some(number(lang, args.next(), "--days")?),
            "--calibrate" | "--calibrar" => {
                parsed.calibrate = Some(number(lang, args.next(), &arg)?)
            }
            "--tab" | "--pestana" => {
                parsed.tab = Some(
                    args.next()
                        .as_deref()
                        .and_then(tab_named)
                        .ok_or_else(|| fill(t.err_tab_values, &[("flag", &arg)]))?,
                )
            }
            "--window" | "--ventana" => {
                parsed.window = Some(
                    args.next()
                        .as_deref()
                        .and_then(window_named)
                        .ok_or_else(|| fill(t.err_window_values, &[("flag", &arg)]))?,
                )
            }
            "--reset-at" => {
                parsed.reset_at = Some(
                    args.next()
                        .as_deref()
                        .and_then(plan::parse_reset_at)
                        .ok_or_else(|| t.err_reset_at.to_string())?,
                )
            }
            "-h" | "--help" => return Ok(None),
            other => return Err(fill(t.err_unknown_option, &[("option", other)])),
        }
    }
    if parsed.once && parsed.frame {
        return Err(t.err_once_and_frame.into());
    }
    if (parsed.tab.is_some() || parsed.window.is_some()) && !parsed.frame {
        return Err(t.err_view_flags_need_frame.into());
    }
    if parsed.days == Some(0) {
        return Err(t.err_days_min.into());
    }
    if parsed.calibrate.is_some_and(|p| !(p > 0.0 && p <= 100.0)) {
        return Err(fill(t.err_percent_range, &[("flag", "--calibrate")]));
    }
    Ok(Some(parsed))
}

fn number<T: std::str::FromStr>(
    lang: Lang,
    value: Option<String>,
    flag: &str,
) -> Result<T, String> {
    let t = lang.texts();
    value
        .ok_or_else(|| fill(t.err_needs_value, &[("flag", flag)]))?
        .parse()
        .map_err(|_| fill(t.err_needs_number, &[("flag", flag)]))
}

fn config(days: u32, lang: Lang) -> Result<source::Config, String> {
    let t = lang.texts();
    let profile = std::env::var_os("USERPROFILE").ok_or(t.err_no_user_dir)?;
    let local = std::env::var_os("LOCALAPPDATA").ok_or(t.err_no_local_appdata)?;
    let home = match std::env::var_os("TOKEN_MONITOR_HOME") {
        Some(dir) => PathBuf::from(dir),
        None => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            exe.parent()
                .map(|d| d.join("..").join("var").join("token-monitor"))
                .ok_or(t.err_no_program_dir)?
        }
    };
    Ok(source::Config {
        projects: PathBuf::from(profile).join(".claude").join("projects"),
        desktop: PathBuf::from(local).join("Claude-Data"),
        home,
        days,
        lang,
    })
}

/// Reads everything there is to read, however long it takes, and gives the Console a moment
/// to answer when a key is set (the one-shot modes print right away otherwise).
fn read_all(source: &mut source::Source) -> Snapshot {
    loop {
        let snap = source.step(Duration::from_secs(60));
        if snap.loading.is_none() {
            let _ = source.save_cache();
            return wait_for_api(source, snap);
        }
    }
}

fn wait_for_api(source: &source::Source, mut snap: Snapshot) -> Snapshot {
    let deadline = std::time::Instant::now() + API_WAIT;
    while matches!(snap.api, collect::ApiState::Loading) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
        snap = source.snapshot();
    }
    snap
}

/// `2026-12-25T13:00:00Z` for a unix time.
fn utc_text(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0).map_or_else(
        || unix.to_string(),
        |t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    )
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    // Even a bad command line is answered in the language that was asked for.
    let lang = find_lang(&raw).unwrap_or_default();
    let t = lang.texts();
    let args = match parse_args(raw.into_iter()) {
        Ok(Some(args)) => args,
        Ok(None) => {
            print!("{}", t.usage);
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("{message}\n\n{}", t.usage);
            return ExitCode::from(2);
        }
    };
    let cfg = match config(args.days.unwrap_or(DEFAULT_DAYS), lang) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let live = !args.once && !args.frame && args.calibrate.is_none() && args.reset_at.is_none();
    let home = cfg.home.clone();

    if let Some(anchor) = args.reset_at {
        let file = source::plan_file(&home);
        if let Err(e) = plan::set_reset(&file, anchor, source::default_plan()) {
            eprintln!(
                "{}",
                fill(t.reset_save_failed, &[("error", &e.to_string())])
            );
            return ExitCode::FAILURE;
        }
        println!("{}", fill(t.reset_saved, &[("when", &utc_text(anchor))]));
        if !args.once && !args.frame && args.calibrate.is_none() {
            return ExitCode::SUCCESS;
        }
    }

    let mut source = source::Source::new(cfg, args.once || args.frame || live);

    if let Some(percent) = args.calibrate {
        let snap = read_all(&mut source);
        let week_cost = snap.total[1].cost;
        return match source.plan().calibrated(week_cost, percent) {
            Some(plan) => match plan.save(&source::plan_file(&home)) {
                Ok(()) => {
                    println!(
                        "{}",
                        fill(
                            t.calibrated,
                            &[
                                ("cost", &view::money(lang, week_cost)),
                                ("percent", &percent.to_string()),
                                ("cap", &view::money(lang, plan.cap_usd.unwrap_or(0.0))),
                            ]
                        )
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!(
                        "{}",
                        fill(t.calibrate_save_failed, &[("error", &e.to_string())])
                    );
                    ExitCode::FAILURE
                }
            },
            None => {
                eprintln!("{}", t.calibrate_impossible);
                ExitCode::FAILURE
            }
        };
    }

    if args.once {
        let snap = read_all(&mut source);
        return match serde_json::to_string_pretty(&snap) {
            Ok(json) => {
                println!("{json}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{}", fill(t.serialize_failed, &[("error", &e.to_string())]));
                ExitCode::FAILURE
            }
        };
    }

    if args.frame {
        let snap = read_all(&mut source);
        let ui = view::UiState {
            tab: args.tab.unwrap_or(view::Tab::Sessions),
            window: args.window.unwrap_or(0),
            scroll: 0,
            lang,
        };
        let clock = chrono::Local::now().format("%H:%M").to_string();
        println!(
            "{}",
            view::render_plain(&view::layout(&snap, &ui, FRAME_WIDTH, &clock, 0))
        );
        return ExitCode::SUCCESS;
    }

    if !std::io::stdout().is_terminal() {
        eprintln!("{}", t.live_needs_console);
        return ExitCode::from(2);
    }
    let (snap_tx, snap_rx) = mpsc::channel();
    let (refresh_tx, refresh_rx) = mpsc::channel::<()>();
    // The reader runs on its own thread: the screen never waits for a file.
    std::thread::spawn(move || {
        let mut saved = std::time::Instant::now();
        let mut was_loading = true;
        loop {
            let snap = source.step(STEP_BUDGET);
            let loading = snap.loading.is_some();
            if snap_tx.send(snap).is_err() {
                return; // the screen is gone
            }
            if !loading {
                // Save once the history is read, then now and then.
                if was_loading || saved.elapsed() >= CACHE_EVERY {
                    let _ = source.save_cache();
                    saved = std::time::Instant::now();
                }
                let _ = refresh_rx.recv_timeout(REFRESH_EVERY);
            }
            was_loading = loading;
        }
    });
    match tui::run(snap_rx, refresh_tx, lang) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", fill(t.screen_error, &[("error", &e.to_string())]));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Args>, String> {
        parse_args(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn no_arguments_means_the_live_screen_in_english() {
        let args = parse(&[]).unwrap().unwrap();
        assert_eq!(args, Args::default());
        assert_eq!(args.lang, Lang::En);
    }

    #[test]
    fn the_spanish_flags_still_work() {
        let a = parse(&[
            "--frame",
            "--pestana",
            "modelos",
            "--ventana",
            "semana",
            "--days",
            "7",
        ])
        .unwrap()
        .unwrap();
        assert!(
            a.frame && a.tab == Some(view::Tab::Models) && a.window == Some(1) && a.days == Some(7)
        );
        for (name, tab) in [
            ("sesiones", view::Tab::Sessions),
            ("trabajo", view::Tab::Work),
            ("para-que", view::Tab::Categories),
            ("modelos", view::Tab::Models),
            ("api", view::Tab::Api),
        ] {
            let a = parse(&["--frame", "--pestana", name]).unwrap().unwrap();
            assert_eq!(a.tab, Some(tab), "{name}");
        }
        for (name, window) in [("hoy", 0), ("semana", 1), ("30dias", 2)] {
            let a = parse(&["--frame", "--ventana", name]).unwrap().unwrap();
            assert_eq!(a.window, Some(window), "{name}");
        }
        assert_eq!(
            parse(&["--calibrar", "39"]).unwrap().unwrap().calibrate,
            Some(39.0)
        );
    }

    #[test]
    fn the_tab_flag_takes_the_english_names() {
        for (name, tab) in [
            ("sessions", view::Tab::Sessions),
            ("jobs", view::Tab::Work),
            ("purposes", view::Tab::Categories),
            ("models", view::Tab::Models),
            ("api", view::Tab::Api),
        ] {
            let a = parse(&["--frame", "--tab", name]).unwrap().unwrap();
            assert_eq!(a.tab, Some(tab), "{name}");
        }
        assert_eq!(
            parse(&["--frame", "--tab", "nope"]).unwrap_err(),
            "--tab: sessions, jobs, purposes, models or api"
        );
        assert!(parse(&["--tab", "api"]).is_err(), "needs --frame");
    }

    #[test]
    fn the_window_flag_takes_the_english_names() {
        for (name, window) in [("today", 0), ("week", 1), ("30d", 2)] {
            let a = parse(&["--frame", "--window", name]).unwrap().unwrap();
            assert_eq!(a.window, Some(window), "{name}");
        }
        assert_eq!(
            parse(&["--frame", "--window", "year"]).unwrap_err(),
            "--window: today, week or 30d"
        );
        assert!(parse(&["--window", "week"]).is_err(), "needs --frame");
    }

    #[test]
    fn the_calibrate_flag_takes_a_percentage() {
        assert_eq!(
            parse(&["--calibrate", "39"]).unwrap().unwrap().calibrate,
            Some(39.0)
        );
        assert_eq!(
            parse(&["--calibrate", "140"]).unwrap_err(),
            "--calibrate needs a percentage between 1 and 100"
        );
        assert!(parse(&["--calibrate", "0"]).is_err());
        assert!(parse(&["--calibrate"]).is_err());
        assert!(parse(&["--calibrate", "abc"]).is_err());
    }

    #[test]
    fn the_lang_flag_picks_the_language_of_the_screen_and_of_the_errors() {
        assert_eq!(parse(&["--lang", "es"]).unwrap().unwrap().lang, Lang::Es);
        assert_eq!(parse(&["--lang", "EN"]).unwrap().unwrap().lang, Lang::En);
        assert_eq!(
            parse(&["--days", "1", "--lang", "es"])
                .unwrap()
                .unwrap()
                .days,
            Some(1),
            "the position of --lang does not matter"
        );
        assert_eq!(parse(&["--lang", "fr"]).unwrap_err(), "--lang: en or es");
        assert!(parse(&["--lang"]).is_err());
        assert_eq!(
            parse(&["--lang", "es", "--calibrate", "0"]).unwrap_err(),
            "--calibrate necesita un porcentaje entre 1 y 100"
        );
        assert_eq!(
            parse(&["--lang", "es", "--port", "1"]).unwrap_err(),
            "opcion desconocida: --port"
        );
        assert_eq!(
            parse(&["--port", "1"]).unwrap_err(),
            "unknown option: --port"
        );
    }

    #[test]
    fn the_reset_at_flag_reads_an_iso_time_and_refuses_the_rest() {
        let a = parse(&["--reset-at", "2026-12-25T13:00:00Z"])
            .unwrap()
            .unwrap();
        assert_eq!(a.reset_at, Some(1_798_203_600));
        for bad in ["2026-12-25", "soon", "2026-13-45T00:00:00Z", ""] {
            let message = parse(&["--reset-at", bad]).unwrap_err();
            assert!(
                message.starts_with("--reset-at needs an ISO 8601"),
                "{bad}: {message}"
            );
        }
        assert!(parse(&["--reset-at"]).is_err());
        assert!(
            parse(&["--lang", "es", "--reset-at", "x"])
                .unwrap_err()
                .starts_with("--reset-at necesita")
        );
        assert_eq!(utc_text(1_798_203_600), "2026-12-25T13:00:00Z");
    }

    #[test]
    fn other_options_are_parsed_and_bad_combinations_are_refused() {
        assert!(parse(&["--once"]).unwrap().unwrap().once);
        assert!(parse(&["--help"]).unwrap().is_none());
        assert!(parse(&["--once", "--frame"]).is_err());
        assert!(parse(&["--pestana", "api"]).is_err(), "needs --frame");
        assert!(parse(&["--frame", "--pestana", "otra"]).is_err());
        assert!(parse(&["--days", "0"]).is_err());
        assert!(parse(&["--days"]).is_err());
        assert!(parse(&["--calibrar", "0"]).is_err());
        assert!(parse(&["--calibrar", "140"]).is_err());
        assert!(parse(&["--port", "1"]).is_err());
    }

    #[test]
    fn the_help_text_is_written_in_the_chosen_language() {
        let en = Lang::En.texts().usage;
        assert!(
            en.contains("--tab T") && en.contains("--calibrate PCT") && en.contains("--reset-at")
        );
        assert!(en.contains("--lang L") && en.contains("pestana"));
        assert!(
            en.contains("\n                     [--once")
                && en.contains("\n                   e.g. 2026"),
            "continuation lines keep their indentation"
        );
        let es = Lang::Es.texts().usage;
        assert!(
            es.contains("--pestana P")
                && es.contains("--calibrar PCT")
                && es.contains("--reset-at")
        );
        assert_eq!(
            find_lang(&["--help".into(), "--lang".into(), "es".into()]),
            Ok(Lang::Es)
        );
    }
}
